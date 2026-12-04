-- P5 step 7A (ADR 0003): liquidity forecasting uses its owners' facts, not their tables.
--
-- Finance's forecasting read data's warehouse (analytics.liquidity_history, analytics.watermarks), controls' staff
-- grants (controls.require_staff) and cases (controls.open_case, controls.cases), and appended to controls' audit
-- (controls.append_audit). Instead:
--  * staff checks read the facts controls reports for one statement (`bank.actor_grants`, as data does since 5B);
--  * the finance service asks data for the outflow history and the warehouse watermark (data.liquidity_facts, over
--    `POST /internal/v1/data/liquidity-facts` or in process) and passes them in. record_forecast refuses facts that
--    are not for the active policy's plan or are older than 300 seconds; reproduce_forecast refuses history that is
--    not at the forecast's own fact cut. The forecast stays reproducible: the history carries its fact cut;
--  * an escalation's case is requested by event (liquidity-case.requested, with the case id finance chose); controls
--    opens it (controls.open_liquidity_case) and announces its states (case.changed), which finance keeps
--    (finance.liquidity_case_states). Until controls has opened it the case is PENDING, which is not closed, so one
--    episode still reuses one case;
--  * liquidity audit records go to controls as audit.recorded events (stream `liquidity`);
--  * finance.digest uses finance's own canonical JSON (the same algorithm as core's, so digests are unchanged).

-- ===================== finance's own helpers =====================

CREATE FUNCTION finance.canonical(p_value jsonb) RETURNS text
LANGUAGE plpgsql IMMUTABLE STRICT SET search_path=pg_catalog,finance AS $$
DECLARE result text;
BEGIN
 CASE jsonb_typeof(p_value)
 WHEN 'object' THEN SELECT '{'||coalesce(string_agg(to_jsonb(k)::text||':'||finance.canonical(v),',' ORDER BY k COLLATE "C"),'')||'}' INTO result FROM jsonb_each(p_value) AS t(k,v);
 WHEN 'array' THEN SELECT '['||coalesce(string_agg(finance.canonical(v),',' ORDER BY n),'')||']' INTO result FROM jsonb_array_elements(p_value) WITH ORDINALITY AS t(v,n);
 ELSE result:=p_value::text;
 END CASE;
 RETURN result;
END $$;

CREATE OR REPLACE FUNCTION finance.digest(p jsonb) RETURNS text LANGUAGE sql IMMUTABLE SET search_path=pg_catalog AS $$
 SELECT encode(sha256(convert_to(finance.canonical(p),'UTF8')),'hex') $$;

-- One finance event as the only version of its aggregate.
CREATE FUNCTION finance.stage_event(p_type text,p_aggregate uuid,p_data jsonb) RETURNS uuid
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,finance AS $$
DECLARE target uuid:=gen_random_uuid();e jsonb;BEGIN
 e:=jsonb_build_object('eventId',target,'eventType',p_type,'schemaVersion',1,'producer','finance','aggregateId',p_aggregate,'aggregateVersion',1,
  'occurredAt',finance.utc(clock_timestamp()),'correlationId',p_aggregate,'causationId',p_aggregate::text,'data',p_data);
 INSERT INTO finance.outbox(event_id,aggregate_id,aggregate_version,document,fingerprint) VALUES(target,p_aggregate,1,e,encode(sha256(convert_to(finance.canonical(e),'UTF8')),'hex'));
 RETURN target;
END $$;

-- The person and current unscoped role grants controls reported for this statement.
CREATE FUNCTION finance.actor_grants(p_person uuid) RETURNS text[] LANGUAGE plpgsql STABLE SET search_path=pg_catalog AS $$
DECLARE g jsonb:=nullif(current_setting('bank.actor_grants',true),'')::jsonb;BEGIN
 IF g IS NULL OR p_person IS NULL OR g->>'personId' IS DISTINCT FROM p_person::text OR jsonb_typeof(g->'roles') IS DISTINCT FROM 'array' THEN
  RAISE EXCEPTION 'Current canonical identity required'; END IF;
 RETURN ARRAY(SELECT jsonb_array_elements_text(g->'roles'));
END $$;

CREATE OR REPLACE FUNCTION finance.require_liquidity(p_actor jsonb,p_person uuid,p_roles text[]) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog AS $$ BEGIN
 IF p_person IS NULL THEN RAISE EXCEPTION 'Current canonical identity required'; END IF;
 IF p_actor->>'trust' IS DISTINCT FROM 'WORKFORCE' THEN RAISE EXCEPTION 'Current trust context required'; END IF;
 IF NOT (finance.actor_grants(p_person) && p_roles) THEN RAISE EXCEPTION 'Current operations role required'; END IF;
END $$;

CREATE OR REPLACE FUNCTION finance.liquidity_audit(p_actor jsonb,p_person uuid,p_action text,p_resource text,p_outcome text,p_reason text) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog AS $$
DECLARE target uuid:=gen_random_uuid();BEGIN
 PERFORM finance.stage_event('audit.recorded',target,jsonb_build_object('auditId',target,'stream','liquidity','record',
  jsonb_build_object('actorIssuer',coalesce(p_actor->>'issuer','urn:piggybank:finance'),
  'actorSubject',coalesce(p_actor->>'subject','liquidity-forecast'),'actorPersonId',p_person,'representedParty',NULL,'action',p_action,'resource',p_resource,
  'outcome',p_outcome,'policyVersion','liquidity-v1','reasonCode',p_reason,'correlationId',gen_random_uuid(),'occurredAt',finance.utc(clock_timestamp()))));
END $$;

-- ===================== escalation cases =====================

CREATE TABLE finance.liquidity_case_states(case_id uuid PRIMARY KEY,state text NOT NULL CHECK(state IN ('OPEN','INFORMATION_REQUIRED','PROPOSED','CLOSED')),
 version bigint NOT NULL CHECK(version>0),recorded_at timestamptz NOT NULL DEFAULT clock_timestamp());
CREATE INDEX liquidity_escalation_case ON finance.liquidity_escalations(case_id);

-- From controls' case.changed: kept only for finance's own escalation cases, and only when newer.
CREATE FUNCTION finance.record_case_state(p_case uuid,p_state text,p_version bigint) RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,finance AS $$ BEGIN
 IF p_case IS NULL OR p_state IS NULL OR coalesce(p_version,0)<1 THEN RAISE EXCEPTION 'Invalid case fact' USING ERRCODE='22023'; END IF;
 IF NOT EXISTS(SELECT 1 FROM finance.liquidity_escalations WHERE case_id=p_case) THEN RETURN false; END IF;
 INSERT INTO finance.liquidity_case_states(case_id,state,version) VALUES(p_case,p_state,p_version)
  ON CONFLICT(case_id) DO UPDATE SET state=EXCLUDED.state,version=EXCLUDED.version,recorded_at=clock_timestamp() WHERE finance.liquidity_case_states.version<EXCLUDED.version;
 RETURN FOUND;
END $$;

CREATE FUNCTION controls.open_liquidity_case(p_case uuid,p_origin uuid,p_queue text,p_next text,p_severity text) RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
DECLARE made uuid;BEGIN
 IF p_case IS NULL OR p_origin IS NULL OR p_queue IS DISTINCT FROM 'finance-operations' OR p_next IS NULL OR p_next NOT IN ('RESTORE_LIQUIDITY_BUFFER','RESTORE_LIQUIDITY_EVIDENCE')
  OR p_severity IS NULL OR p_severity NOT IN ('HIGH','CRITICAL') THEN RAISE EXCEPTION 'Invalid liquidity case' USING ERRCODE='22023'; END IF;
 INSERT INTO controls.cases(id,kind,origin_id,resource_id,queue,severity,next_action,deadline) VALUES(p_case,'FINANCE',p_origin,p_origin,p_queue,p_severity,p_next,clock_timestamp()+interval '4 hours')
  ON CONFLICT DO NOTHING RETURNING id INTO made;
 IF made IS NULL THEN RETURN false; END IF;
 PERFORM controls.case_changed(made,jsonb_build_object('issuer','urn:piggybank:finance','subject','liquidity-forecast'),'case.created');
 RETURN true;
END $$;

-- ===================== data's facts =====================

-- Outflow histories (each at its own or the current fact cut) and the ledger-entries watermark, in one snapshot.
CREATE FUNCTION data.liquidity_facts(p_requests jsonb) RETURNS jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
DECLARE w analytics.watermarks;r jsonb;histories jsonb:='[]'::jsonb;BEGIN
 IF jsonb_typeof(p_requests) IS DISTINCT FROM 'array' OR jsonb_array_length(p_requests) NOT BETWEEN 1 AND 20 THEN
  RAISE EXCEPTION 'Bounded liquidity history requests required' USING ERRCODE='22023'; END IF;
 FOR r IN SELECT * FROM jsonb_array_elements(p_requests) LOOP
  IF jsonb_typeof(r->'kinds') IS DISTINCT FROM 'array' OR r->>'businessDate' IS NULL OR coalesce((r->>'days')::integer,0) NOT BETWEEN 1 AND 1000 THEN
   RAISE EXCEPTION 'Invalid liquidity history request' USING ERRCODE='22023'; END IF;
  histories:=histories||jsonb_build_array(analytics.liquidity_history((r->>'businessDate')::date,(r->>'days')::integer,
   ARRAY(SELECT jsonb_array_elements_text(r->'kinds')),(r->>'factCut')::bigint));
 END LOOP;
 SELECT * INTO w FROM analytics.watermarks WHERE dataset='ledger_entries';
 RETURN jsonb_build_object('observedAt',data.utc_text(clock_timestamp()),'histories',histories,
  'watermark',jsonb_build_object('checkedAt',data.utc_text(w.checked_at),
   'highWater',CASE WHEN w.high_water IS NULL OR w.high_water='-infinity' THEN NULL ELSE data.utc_text(w.high_water) END));
END $$;

-- ===================== forecasting =====================

-- What a new forecast needs from data: the active policy's history window.
CREATE FUNCTION finance.forecast_plan() RETURNS jsonb LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 SELECT jsonb_build_object('businessDate',(clock_timestamp() AT TIME ZONE 'UTC')::date,
  'days',(p.document->'model'->>'lookbackDays')::integer+(p.document->'model'->>'backtestDays')::integer,'kinds',p.document->'model'->'outflowKinds')
 FROM finance.liquidity_policy_head h JOIN finance.liquidity_policies p ON p.version=h.active_version $$;

-- What reproducing forecast p_id needs: its own window at its own fact cut.
CREATE FUNCTION finance.forecast_history_request(p_id uuid) RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
DECLARE f finance.liquidity_forecasts;BEGIN
 SELECT * INTO f FROM finance.liquidity_forecasts WHERE id=p_id;IF NOT FOUND THEN RAISE EXCEPTION 'Forecast unavailable' USING ERRCODE='P0002'; END IF;
 RETURN jsonb_build_object('businessDate',f.business_date,'days',(f.history->>'days')::integer,'kinds',f.history->'kinds','factCut',(f.history->>'factCut')::bigint);
END $$;

-- What the outcome view needs: each recent past forecast's next-day actual outflow.
CREATE FUNCTION finance.outcome_requests() RETURNS jsonb LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 SELECT coalesce(jsonb_agg(jsonb_build_object('forecastId',f.id,'businessDate',f.business_date+1,'days',1,'kinds',f.history->'kinds') ORDER BY f.created_at DESC),'[]'::jsonb)
 FROM (SELECT * FROM finance.liquidity_forecasts WHERE business_date<(clock_timestamp() AT TIME ZONE 'UTC')::date ORDER BY created_at DESC LIMIT 10) f $$;

-- Facts are {observedAt, history, watermark: {checkedAt, highWater}} for exactly the plan.
CREATE FUNCTION finance.require_forecast_facts(p_facts jsonb,p_plan jsonb) RETURNS void LANGUAGE plpgsql STABLE SET search_path=pg_catalog AS $$ BEGIN
 IF jsonb_typeof(p_facts) IS DISTINCT FROM 'object' OR jsonb_typeof(p_facts->'history') IS DISTINCT FROM 'object'
  OR jsonb_typeof(p_facts->'history'->'series') IS DISTINCT FROM 'array' OR jsonb_typeof(p_facts->'watermark') IS DISTINCT FROM 'object' OR p_facts->>'observedAt' IS NULL
 THEN RAISE EXCEPTION 'Liquidity facts required' USING ERRCODE='22023'; END IF;
 IF (p_facts->>'observedAt')::timestamptz<clock_timestamp()-interval '300 seconds' THEN RAISE EXCEPTION 'Liquidity facts are stale' USING ERRCODE='40001'; END IF;
 IF (p_facts->'history'->>'businessDate')::date IS DISTINCT FROM (p_plan->>'businessDate')::date
  OR (p_facts->'history'->>'days')::integer IS DISTINCT FROM (p_plan->>'days')::integer OR p_facts->'history'->'kinds' IS DISTINCT FROM p_plan->'kinds'
 THEN RAISE EXCEPTION 'Liquidity facts are not for the current plan' USING ERRCODE='40001'; END IF;
END $$;

CREATE FUNCTION finance.record_forecast(p_actor jsonb,p_person uuid,p_liquidity jsonb,p_facts jsonb) RETURNS jsonb
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog AS $$
DECLARE h finance.liquidity_policy_head;pol jsonb;pol_digest text;hist jsonb;inputs jsonb;v_out jsonb;target uuid:=gen_random_uuid();v_day date:=(clock_timestamp() AT TIME ZONE 'UTC')::date;
 checked timestamptz;active finance.liquidity_restrictions;v_case uuid;v_reused boolean:=false;v_kind text;act uuid;details jsonb;BEGIN
 IF p_person IS NOT NULL THEN PERFORM finance.require_liquidity(p_actor,p_person,ARRAY['finance_adjuster','finance_approver']);
 ELSIF p_actor->>'trust' IS DISTINCT FROM 'SERVICE' THEN RAISE EXCEPTION 'Current trust context required'; END IF;
 IF jsonb_typeof(p_liquidity)<>'object' OR p_liquidity->>'status' NOT IN ('FRESH','STALE','MISSING','INVALID','UNAVAILABLE')
  OR (p_liquidity->>'status'='FRESH' AND NOT finance.minor_text(p_liquidity->'available')) THEN RAISE EXCEPTION 'Invalid liquidity observation' USING ERRCODE='22023'; END IF;
 PERFORM pg_advisory_xact_lock(hashtext('finance.liquidity'));
 SELECT * INTO STRICT h FROM finance.liquidity_policy_head;
 SELECT document,digest INTO STRICT pol,pol_digest FROM finance.liquidity_policies WHERE version=h.active_version;
 PERFORM finance.require_forecast_facts(p_facts,finance.forecast_plan());
 hist:=p_facts->'history';
 checked:=(p_facts->'watermark'->>'checkedAt')::timestamptz;
 inputs:=jsonb_build_object('asOf',finance.utc(clock_timestamp()),'businessDate',v_day,'liquidity',p_liquidity,
  'warehouse',jsonb_build_object('checkedAt',finance.utc(checked),'highWater',finance.utc((p_facts->'watermark'->>'highWater')::timestamptz),
   'lagSeconds',CASE WHEN checked IS NULL THEN NULL ELSE floor(extract(epoch FROM clock_timestamp()-checked)) END));
 v_out:=finance.forecast_compute(pol,inputs,hist);
 INSERT INTO finance.liquidity_forecasts VALUES(target,h.active_version,v_day,inputs,hist,v_out,v_out->>'status',v_out->>'outcome',
  finance.digest(jsonb_build_object('policyVersion',h.active_version,'policyDigest',pol_digest,'inputs',inputs,'history',hist,'output',v_out)),p_actor,p_person,clock_timestamp());
 PERFORM finance.liquidity_audit(p_actor,p_person,'liquidity.forecast-recorded',target::text,v_out->>'outcome',v_out->>'status');
 v_kind:=CASE v_out->>'outcome' WHEN 'BREACH' THEN 'BREACH' WHEN 'DEGRADED' THEN 'DEGRADED' END;
 IF v_kind IS NOT NULL THEN
  active:=finance.active_restriction();
  -- One owned case per episode: reuse a case of the same kind that is not closed (or the active restriction's case).
  IF v_kind='BREACH' AND active.id IS NOT NULL THEN v_case:=active.case_id;v_reused:=true;
  ELSE
   SELECT e.case_id INTO v_case FROM finance.liquidity_escalations e LEFT JOIN finance.liquidity_case_states c ON c.case_id=e.case_id
    WHERE e.kind=v_kind AND coalesce(c.state,'PENDING')<>'CLOSED' ORDER BY e.created_at DESC LIMIT 1;
   v_reused:=v_case IS NOT NULL;
   IF v_case IS NULL THEN
    v_case:=gen_random_uuid();
    PERFORM finance.stage_event('liquidity-case.requested',v_case,jsonb_build_object('caseId',v_case,'originId',target,'queue',pol->'escalation'->>'queue',
     'nextAction',CASE v_kind WHEN 'BREACH' THEN 'RESTORE_LIQUIDITY_BUFFER' ELSE 'RESTORE_LIQUIDITY_EVIDENCE' END,'severity',pol->'escalation'->>'severity'));
   END IF;
  END IF;
  INSERT INTO finance.liquidity_escalations VALUES(gen_random_uuid(),target,v_kind,v_case,v_reused,clock_timestamp());
  PERFORM finance.liquidity_audit(p_actor,p_person,'liquidity.escalated',v_case::text,'RECORDED',v_kind);
  IF v_kind='BREACH' AND active.id IS NULL THEN
   INSERT INTO finance.liquidity_restrictions VALUES(gen_random_uuid(),target,ARRAY(SELECT jsonb_array_elements_text(pol->'restrictedActions')),v_case,clock_timestamp());
   PERFORM finance.liquidity_audit(p_actor,p_person,'liquidity.restricted',target::text,'RECORDED','POLICY_BREACH');
  END IF;
 END IF;
 IF v_out->>'prefundingMinor' IS NOT NULL AND (v_out->>'prefundingMinor')::numeric>0 THEN
  act:=gen_random_uuid();
  details:=jsonb_build_object('kind','SETTLEMENT_PREFUNDING','executionId',act,'forecastId',target,'policyVersion',h.active_version,'amountMinor',v_out->>'prefundingMinor',
   'currency','TST','fromAccount','4f1a780b-3e31-48ef-a294-00000000f1d0','toAccount','4f1a780b-3e31-48ef-a294-000000000003','label','SYNTHETIC','formatVersion',1);
  INSERT INTO finance.liquidity_actions VALUES(act,target,'SETTLEMENT_PREFUNDING',details,finance.digest(details),(v_out->>'prefundingMinor')::bigint,clock_timestamp());
  PERFORM finance.liquidity_audit(p_actor,p_person,'liquidity.action-proposed',act::text,'RECORDED','CONFIRMED_BREACH');
 END IF;
 RETURN finance.forecast_document(target);
END $$;

CREATE FUNCTION finance.reproduce_forecast(p_actor jsonb,p_person uuid,p_id uuid,p_history jsonb) RETURNS jsonb
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog AS $$
DECLARE f finance.liquidity_forecasts;pol jsonb;pol_digest text;v_out jsonb;v_digest text;v_matched boolean;BEGIN
 PERFORM finance.require_liquidity(p_actor,p_person,ARRAY['finance_adjuster','finance_approver']);
 SELECT * INTO f FROM finance.liquidity_forecasts WHERE id=p_id;IF NOT FOUND THEN RAISE EXCEPTION 'Forecast unavailable' USING ERRCODE='P0002'; END IF;
 IF jsonb_typeof(p_history) IS DISTINCT FROM 'object' OR jsonb_typeof(p_history->'series') IS DISTINCT FROM 'array'
  OR (p_history->>'factCut')::bigint IS DISTINCT FROM (f.history->>'factCut')::bigint OR (p_history->>'businessDate')::date IS DISTINCT FROM f.business_date
  OR (p_history->>'days')::integer IS DISTINCT FROM (f.history->>'days')::integer OR p_history->'kinds' IS DISTINCT FROM f.history->'kinds'
 THEN RAISE EXCEPTION 'History is not at the forecast''s fact cut' USING ERRCODE='22023'; END IF;
 SELECT document,digest INTO STRICT pol,pol_digest FROM finance.liquidity_policies WHERE version=f.policy_version;
 v_out:=finance.forecast_compute(pol,f.inputs,p_history);
 v_digest:=finance.digest(jsonb_build_object('policyVersion',f.policy_version,'policyDigest',pol_digest,'inputs',f.inputs,'history',p_history,'output',v_out));
 v_matched:=v_digest=f.digest;
 INSERT INTO finance.liquidity_reproductions VALUES(gen_random_uuid(),p_id,v_matched,v_digest,p_actor,p_person,clock_timestamp());
 PERFORM finance.liquidity_audit(p_actor,p_person,'liquidity.forecast-reproduced',p_id::text,CASE WHEN v_matched THEN 'MATCHED' ELSE 'MISMATCH' END,'REPRODUCTION');
 RETURN jsonb_build_object('forecastId',p_id,'matched',v_matched,'digest',f.digest,'recomputedDigest',v_digest);
END $$;

CREATE OR REPLACE FUNCTION finance.forecast_document(p_id uuid) RETURNS jsonb LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 SELECT jsonb_build_object('id',f.id,'policyVersion',f.policy_version,'businessDate',f.business_date,'status',f.status,'outcome',f.outcome,'digest',f.digest,
  'inputs',f.inputs,'history',f.history,'output',f.output,'requestedBy',coalesce(f.requested_by->>'subject','service'),'automatic',f.requested_person IS NULL,
  'createdAt',finance.utc(f.created_at),
  'escalation',(SELECT jsonb_build_object('kind',e.kind,'caseId',e.case_id,'reused',e.reused,'caseState',coalesce(c.state,'PENDING')) FROM finance.liquidity_escalations e
   LEFT JOIN finance.liquidity_case_states c ON c.case_id=e.case_id WHERE e.forecast_id=f.id),
  'restrictionId',(SELECT r.id FROM finance.liquidity_restrictions r WHERE r.forecast_id=f.id),
  'action',(SELECT jsonb_build_object('id',a.id,'amountMinor',a.amount_minor::text,'state',finance.action_state(a.id)) FROM finance.liquidity_actions a WHERE a.forecast_id=f.id),
  'reproductions',(SELECT coalesce(jsonb_agg(jsonb_build_object('matched',r.matched,'at',finance.utc(r.created_at)) ORDER BY r.created_at),'[]'::jsonb)
   FROM finance.liquidity_reproductions r WHERE r.forecast_id=f.id))
 FROM finance.liquidity_forecasts f WHERE f.id=p_id $$;

-- p_actuals: {forecastId: next-day outflow minor text} from data's histories for finance.outcome_requests().
CREATE FUNCTION finance.liquidity_view(p_actor jsonb,p_person uuid,p_actuals jsonb) RETURNS jsonb
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog AS $$
DECLARE h finance.liquidity_policy_head;BEGIN
 PERFORM finance.require_liquidity(p_actor,p_person,ARRAY['finance_adjuster','finance_approver']);
 IF jsonb_typeof(p_actuals) IS DISTINCT FROM 'object' THEN RAISE EXCEPTION 'Outcome facts required' USING ERRCODE='22023'; END IF;
 SELECT * INTO STRICT h FROM finance.liquidity_policy_head;
 RETURN jsonb_build_object('activeVersion',h.active_version,'revision',h.revision,
  'restricted',finance.liquidity_restricted('EXTERNAL_SUBMISSION'),
  'policies',(SELECT jsonb_agg(jsonb_build_object('version',p.version,'document',p.document,'digest',p.digest,'proposedBy',p.proposed_by->>'subject',
    'outcome',d.outcome,'decidedBy',d.decided_by->>'subject') ORDER BY p.version DESC) FROM finance.liquidity_policies p LEFT JOIN finance.liquidity_policy_decisions d ON d.version=p.version),
  'forecasts',(SELECT coalesce(jsonb_agg(finance.forecast_document(x.id) ORDER BY x.created_at DESC),'[]'::jsonb)
    FROM (SELECT id,created_at FROM finance.liquidity_forecasts ORDER BY created_at DESC LIMIT 10) x),
  'restrictions',(SELECT coalesce(jsonb_agg(jsonb_build_object('id',r.id,'forecastId',r.forecast_id,'actions',to_jsonb(r.actions),'caseId',r.case_id,'createdAt',finance.utc(r.created_at),
    'active',NOT EXISTS(SELECT 1 FROM finance.liquidity_lift_decisions d WHERE d.restriction_id=r.id AND d.outcome='APPLIED'),
    'lifts',(SELECT coalesce(jsonb_agg(jsonb_build_object('id',l.id,'proposedBy',l.proposed_by->>'subject','outcome',d.outcome,'decidedBy',d.decided_by->>'subject','forecastId',d.forecast_id)
      ORDER BY l.created_at),'[]'::jsonb) FROM finance.liquidity_lifts l LEFT JOIN finance.liquidity_lift_decisions d ON d.lift_id=l.id WHERE l.restriction_id=r.id))
    ORDER BY r.created_at DESC),'[]'::jsonb) FROM finance.liquidity_restrictions r),
  'actions',(SELECT coalesce(jsonb_agg(jsonb_build_object('id',a.id,'forecastId',a.forecast_id,'kind',a.kind,'amountMinor',a.amount_minor::text,'state',finance.action_state(a.id),
    'confirmedBy',c.maker->>'subject','decidedBy',d.checker->>'subject','batchId',e.batch_id,'createdAt',finance.utc(a.created_at)) ORDER BY a.created_at DESC),'[]'::jsonb)
    FROM finance.liquidity_actions a LEFT JOIN finance.liquidity_action_confirmations c ON c.action_id=a.id LEFT JOIN finance.liquidity_action_decisions d ON d.action_id=a.id
    LEFT JOIN finance.liquidity_action_executions e ON e.action_id=a.id),
  'outcomes',(SELECT coalesce(jsonb_agg(jsonb_build_object('forecastId',f.id,'businessDate',f.business_date,'expectedOutflowMinor',f.output->>'expectedOutflowMinor',
    'highOutflowMinor',f.output->>'highOutflowMinor','actualOutflowMinor',p_actuals->>(f.id::text),
    'withinBand',(p_actuals->>(f.id::text))::numeric<=(f.output->>'highOutflowMinor')::numeric) ORDER BY f.created_at DESC),'[]'::jsonb)
    FROM (SELECT * FROM finance.liquidity_forecasts WHERE business_date<(clock_timestamp() AT TIME ZONE 'UTC')::date ORDER BY created_at DESC LIMIT 10) f),
  'evidence','LOCAL_SYNTHETIC_ONLY');
END $$;

REVOKE ALL ON FUNCTION finance.canonical(jsonb),finance.stage_event(text,uuid,jsonb),finance.actor_grants(uuid),finance.record_case_state(uuid,text,bigint),
 controls.open_liquidity_case(uuid,uuid,text,text,text),data.liquidity_facts(jsonb),finance.forecast_plan(),finance.forecast_history_request(uuid),
 finance.outcome_requests(),finance.require_forecast_facts(jsonb,jsonb),finance.record_forecast(jsonb,uuid,jsonb,jsonb),
 finance.reproduce_forecast(jsonb,uuid,uuid,jsonb),finance.liquidity_view(jsonb,uuid,jsonb) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION finance.record_case_state(uuid,text,bigint),finance.forecast_plan(),finance.forecast_history_request(uuid),finance.outcome_requests(),
 finance.record_forecast(jsonb,uuid,jsonb,jsonb),finance.reproduce_forecast(jsonb,uuid,uuid,jsonb),finance.liquidity_view(jsonb,uuid,jsonb) TO bank_finance;
GRANT EXECUTE ON FUNCTION controls.open_liquidity_case(uuid,uuid,text,text,text) TO bank_controls;
GRANT EXECUTE ON FUNCTION data.liquidity_facts(jsonb) TO bank_data;

-- ===================== existing cases =====================

INSERT INTO finance.liquidity_case_states(case_id,state,version)
 SELECT c.id,c.state,c.version FROM controls.cases c WHERE c.id IN (SELECT case_id FROM finance.liquidity_escalations) ON CONFLICT DO NOTHING;

-- ===================== retired signatures =====================

CREATE OR REPLACE FUNCTION finance.record_forecast(p_actor jsonb,p_person uuid,p_liquidity jsonb) RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass data''s liquidity facts (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION finance.reproduce_forecast(p_actor jsonb,p_person uuid,p_id uuid) RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass data''s history at the forecast''s fact cut (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION finance.liquidity_view(p_actor jsonb,p_person uuid) RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass data''s outcome facts (P5)' USING ERRCODE='0A000'; END $$;
REVOKE ALL ON FUNCTION finance.record_forecast(jsonb,uuid,jsonb),finance.reproduce_forecast(jsonb,uuid,uuid),finance.liquidity_view(jsonb,uuid) FROM PUBLIC,bank_finance;
