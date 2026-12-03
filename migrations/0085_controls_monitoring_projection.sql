-- owner: controls. Microservices P5 step 3 (ADR 0003), part B: transaction monitoring reads its own projection of
-- ledger postings instead of data's transaction views and core's journal.
--  * controls.monitoring_postings: one row per customer-account entry of a posted journal batch, recorded from the
--    ledger's journal.batch-posted event (controls' worker, queue controls-monitoring-v1) with the batch the ledger's
--    internal API returns. Only accounts in the ledger's account registry are sent, which is what monitoring
--    evaluated before (evaluate_monitoring returned NOT_APPLICABLE for any other account).
--  * The backfill below copies the postings already projected, once, at migration time.
--  * monitoring_facts, evaluate_monitoring, monitoring_scan and monitoring_tick keep their signatures and results.
--    The scan's 5,000-fact bound now counts customer-account postings only.
CREATE TABLE controls.monitoring_postings(
 batch_id uuid NOT NULL,account_id uuid NOT NULL,operation_id uuid NOT NULL,posting_kind text NOT NULL,posted_at timestamptz NOT NULL,
 delta bigint NOT NULL CHECK(delta<>0),origin_event uuid NOT NULL,recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 PRIMARY KEY(batch_id,account_id)
);
CREATE INDEX monitoring_postings_account ON controls.monitoring_postings(account_id,posted_at);
CREATE INDEX monitoring_postings_posted ON controls.monitoring_postings(posted_at);
CREATE INDEX monitoring_postings_recorded ON controls.monitoring_postings(recorded_at);
REVOKE ALL ON controls.monitoring_postings FROM bank_controls;

INSERT INTO controls.monitoring_postings(batch_id,account_id,operation_id,posting_kind,posted_at,delta,origin_event,recorded_at)
SELECT t.batch_id,t.account_id,t.operation_id,j.posting_kind,j.created_at,e.delta,t.origin_event,t.recorded_at
FROM data.transaction_views t JOIN core.journal_batches j ON j.id=t.batch_id JOIN core.journal_entries e ON e.batch_id=t.batch_id AND e.account_id=t.account_id
WHERE EXISTS(SELECT 1 FROM core.account_registry a WHERE a.id=t.account_id)
ON CONFLICT DO NOTHING;

-- p_batch: {"batchId","operationId","postingKind","postedAt","entries":[{"accountId","deltaMinor"}]} (customer accounts).
CREATE FUNCTION controls.record_postings(p_event uuid,p_batch jsonb) RETURNS integer
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
DECLARE x jsonb;n integer:=0;made integer;BEGIN
 IF p_event IS NULL OR jsonb_typeof(p_batch)<>'object' OR jsonb_typeof(p_batch->'entries')<>'array'
  OR EXISTS(SELECT 1 FROM jsonb_object_keys(p_batch) k WHERE k NOT IN ('batchId','operationId','postingKind','postedAt','entries'))
  OR p_batch->>'batchId' IS NULL OR p_batch->>'operationId' IS NULL OR coalesce(p_batch->>'postingKind','')='' OR p_batch->>'postedAt' IS NULL
 THEN RAISE EXCEPTION 'Invalid journal batch' USING ERRCODE='22023'; END IF;
 FOR x IN SELECT * FROM jsonb_array_elements(p_batch->'entries') LOOP
  INSERT INTO controls.monitoring_postings(batch_id,account_id,operation_id,posting_kind,posted_at,delta,origin_event)
  VALUES((p_batch->>'batchId')::uuid,(x->>'accountId')::uuid,(p_batch->>'operationId')::uuid,p_batch->>'postingKind',(p_batch->>'postedAt')::timestamptz,(x->>'deltaMinor')::bigint,p_event)
  ON CONFLICT DO NOTHING;
  GET DIAGNOSTICS made=ROW_COUNT;n:=n+made;
 END LOOP;
 RETURN n;
END $$;

CREATE OR REPLACE FUNCTION controls.monitoring_facts(p_rule jsonb,p_account uuid,p_from timestamptz,p_to timestamptz)
RETURNS TABLE(batch_id uuid,operation_id uuid,posted_at timestamptz,amount_minor bigint,kind text,origin_event uuid)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 SELECT p.batch_id,p.operation_id,p.posted_at,abs(p.delta),p.posting_kind,p.origin_event
 FROM controls.monitoring_postings p
 WHERE p.account_id=p_account AND p.posted_at>=p_from AND p.posted_at<=p_to
  AND p.posting_kind IN (SELECT jsonb_array_elements_text(p_rule->'kinds'))
  AND CASE WHEN p_rule->>'direction'='DEBIT' THEN p.delta<0 ELSE p.delta>0 END
  AND abs(p.delta)>=(p_rule->>'minAmountMinor')::bigint AND (p_rule->'maxAmountMinor'='null'::jsonb OR abs(p.delta)<=(p_rule->>'maxAmountMinor')::bigint)
 ORDER BY p.posted_at,p.batch_id $$;

CREATE OR REPLACE FUNCTION controls.evaluate_monitoring(p_rule uuid,p_batch uuid,p_account uuid,p_source text,p_actor jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
DECLARE r controls.monitoring_rules;t record;n integer;total numeric;first_at timestamptz;anchor uuid;evidence jsonb;existing controls.monitoring_alerts;target uuid:=gen_random_uuid();made uuid;
BEGIN
 SELECT * INTO STRICT r FROM controls.monitoring_rules WHERE id=p_rule;
 -- Only customer-account postings are projected, so a posting that matches is on a monitored account.
 SELECT * INTO t FROM controls.monitoring_facts(r.document,p_account,'-infinity','infinity') f WHERE f.batch_id=p_batch;
 IF NOT FOUND THEN RETURN jsonb_build_object('result','NOT_APPLICABLE'); END IF;
 PERFORM pg_advisory_xact_lock(hashtextextended('controls.monitoring:'||p_rule||':'||p_account,0));
 SELECT count(*),coalesce(sum(f.amount_minor),0),min(f.posted_at) INTO n,total,first_at
 FROM controls.monitoring_facts(r.document,p_account,t.posted_at-make_interval(secs=>(r.document->>'windowSeconds')::int),t.posted_at) f;
 IF n<(r.document->>'minCount')::int OR total<(r.document->>'minTotalMinor')::numeric THEN RETURN jsonb_build_object('result','NO_MATCH'); END IF;
 SELECT f.operation_id INTO anchor FROM controls.monitoring_facts(r.document,p_account,first_at,t.posted_at) f ORDER BY f.posted_at,f.batch_id LIMIT 1;
 SELECT * INTO existing FROM controls.monitoring_alerts a WHERE a.rule_id=p_rule AND a.account_id=p_account AND (a.anchor_operation=anchor OR a.window_end>=first_at) ORDER BY a.window_end DESC LIMIT 1;
 IF FOUND THEN RETURN jsonb_build_object('result','EXISTING','alertId',existing.id,'caseId',existing.case_id); END IF;
 SELECT jsonb_build_object('ruleId',r.id,'ruleCode',r.code,'ruleVersion',r.version,'ruleDigest',r.digest,'accountId',p_account,'count',n,'totalMinor',total::text,
  'facts',jsonb_agg(jsonb_build_object('batchId',f.batch_id,'operationId',f.operation_id,'postedAt',controls.utc_text(f.posted_at),'amountMinor',f.amount_minor::text,'kind',f.kind,'originEvent',f.origin_event) ORDER BY f.posted_at,f.batch_id))
 INTO evidence FROM controls.monitoring_facts(r.document,p_account,first_at,t.posted_at) f;
 made:=controls.open_case('MONITORING',target,p_account,'controls-operations','INVESTIGATE_MONITORING_ALERT','HIGH',coalesce(p_actor,jsonb_build_object('issuer','urn:piggybank:worker','subject','transaction-monitoring')));
 INSERT INTO controls.monitoring_alerts VALUES(target,p_rule,p_account,anchor,t.operation_id,first_at,t.posted_at,evidence,encode(sha256(convert_to(controls.canonical(evidence),'UTF8')),'hex'),made,p_source,clock_timestamp());
 RETURN jsonb_build_object('result','CREATED','alertId',target,'caseId',made);
END $$;

CREATE OR REPLACE FUNCTION controls.monitoring_scan(p_actor jsonb,p_person uuid,p_from timestamptz,p_to timestamptz) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
DECLARE x record;result jsonb;evaluated integer:=0;created integer:=0;existing integer:=0;target uuid:=gen_random_uuid();BEGIN
 PERFORM controls.require_staff(p_actor,p_person,ARRAY['case_reviewer']);
 IF p_from IS NULL OR p_to IS NULL OR p_to<=p_from OR p_to-p_from>interval '31 days' THEN RAISE EXCEPTION 'Bounded retrospective window required' USING ERRCODE='22023'; END IF;
 IF (SELECT count(*) FROM controls.monitoring_postings p WHERE p.posted_at>=p_from AND p.posted_at<p_to)>5000 THEN RAISE EXCEPTION 'Retrospective window exceeds 5000 facts; narrow it'; END IF;
 FOR x IN SELECT r.id AS rule_id,p.batch_id,p.account_id FROM controls.monitoring_postings p CROSS JOIN controls.current_monitoring_rules() r
  WHERE p.posted_at>=p_from AND p.posted_at<p_to ORDER BY p.posted_at,p.batch_id,p.account_id,r.id LOOP
  result:=controls.evaluate_monitoring(x.rule_id,x.batch_id,x.account_id,'RETROSPECTIVE',p_actor);
  evaluated:=evaluated+1;
  IF result->>'result'='CREATED' THEN created:=created+1; ELSIF result->>'result'='EXISTING' THEN existing:=existing+1; END IF;
 END LOOP;
 INSERT INTO controls.monitoring_scans VALUES(target,p_actor,p_person,p_from,p_to,evaluated,created,existing,clock_timestamp());
 PERFORM controls.append_audit(gen_random_uuid(),'monitoring',jsonb_build_object('actorIssuer',p_actor->>'issuer','actorSubject',p_actor->>'subject','actorPersonId',p_person,'representedParty',NULL,
  'action','monitoring.retrospective-scan','resource',target::text,'outcome','RECORDED','policyVersion','synthetic-v1','reasonCode','DOMAIN_EVENT','correlationId',target,'occurredAt',controls.utc_text(clock_timestamp())));
 RETURN jsonb_build_object('scanId',target,'evaluated',evaluated,'created',created,'existing',existing);
END $$;

CREATE OR REPLACE FUNCTION controls.monitoring_tick(p_limit integer) RETURNS integer
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
DECLARE x record;created integer:=0;result jsonb;BEGIN
 IF p_limit NOT BETWEEN 1 AND 2000 THEN RAISE EXCEPTION 'Bounded monitoring tick required'; END IF;
 FOR x IN SELECT r.id AS rule_id,p.batch_id,p.account_id FROM controls.monitoring_postings p CROSS JOIN controls.current_monitoring_rules() r
  WHERE p.recorded_at>clock_timestamp()-interval '7 days' AND NOT EXISTS(SELECT 1 FROM controls.monitoring_evaluations v WHERE v.rule_id=r.id AND v.batch_id=p.batch_id AND v.account_id=p.account_id)
  ORDER BY p.recorded_at,p.batch_id,p.account_id,r.id LIMIT p_limit LOOP
  result:=controls.evaluate_monitoring(x.rule_id,x.batch_id,x.account_id,'STREAM',NULL);
  INSERT INTO controls.monitoring_evaluations(rule_id,batch_id,account_id) VALUES(x.rule_id,x.batch_id,x.account_id) ON CONFLICT DO NOTHING;
  IF result->>'result'='CREATED' THEN created:=created+1; END IF;
 END LOOP;
 RETURN created;
END $$;

REVOKE ALL ON FUNCTION controls.record_postings(uuid,jsonb) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION controls.record_postings(uuid,jsonb) TO bank_controls;
