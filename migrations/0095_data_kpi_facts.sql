-- P5 step 5H (ADR 0003): outcome KPIs are composed from each owner's KPI facts, not read from other schemas.
--
-- analytics.kpi_compute read journeys' submissions and history, core's registry, accounts and journal, payments'
-- intents, receipts and route-policy decisions, finance's reconciliation runs and liquidity decisions, and controls'
-- change proposals. Each owner now reports its own counts for a window ({from, to, at}) with <schema>.kpi_facts(window),
-- served as POST /internal/v1/<owner>/kpi-facts. data merges them and passes them to analytics.kpi_snapshot, which
-- builds the same KPI document as before: the counts, definitions, targets and labels are unchanged.

-- ===================== owners' facts =====================

-- KPI-01 / KPI-02: onboarding, by first submission in the window.
CREATE FUNCTION journeys.kpi_facts(p_window jsonb) RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,journeys AS $$
DECLARE w_from timestamptz:=(p_window->>'from')::timestamptz;w_to timestamptz:=(p_window->>'to')::timestamptz;w_at timestamptz:=(p_window->>'at')::timestamptz;r jsonb;BEGIN
 IF w_from IS NULL OR w_to IS NULL OR w_at IS NULL OR w_from>=w_to THEN RAISE EXCEPTION 'KPI window required' USING ERRCODE='22023'; END IF;
 WITH sub AS (SELECT application_id,min(created_at) AS submitted_at FROM journeys.submissions GROUP BY application_id
   HAVING min(created_at)>=w_from AND min(created_at)<w_to),
 h AS (SELECT s.application_id,s.submitted_at,
   (SELECT min(x.occurred_at) FROM journeys.history x WHERE x.application_id=s.application_id AND x.state IN ('ACTIVE','DECLINED') AND x.occurred_at<=w_at) AS decided_at,
   EXISTS(SELECT 1 FROM journeys.history x WHERE x.application_id=s.application_id AND x.state IN ('MANUAL_REVIEW','INFORMATION_REQUIRED') AND x.occurred_at<=w_at) AS manual,
   EXISTS(SELECT 1 FROM journeys.history x WHERE x.application_id=s.application_id AND x.state='ACTIVE' AND x.occurred_at<=w_at) AS approved,
   EXISTS(SELECT 1 FROM journeys.history x WHERE x.application_id=s.application_id AND x.state='EXPIRED' AND x.occurred_at<=w_at) AS abandoned FROM sub s),
 m AS (SELECT * FROM h WHERE decided_at IS NOT NULL OR submitted_at+interval '24 hours'<=w_at)
 SELECT jsonb_build_object('onboarding',jsonb_build_object('submitted',(SELECT count(*) FROM h),'mature',(SELECT count(*) FROM m),
   'decidedWithin24h',(SELECT count(*) FROM m WHERE decided_at<=submitted_at+interval '24 hours'),
   'manualReview',(SELECT count(*) FROM m WHERE manual),'abandoned',(SELECT count(*) FROM m WHERE abandoned),'undecidedAfter24h',(SELECT count(*) FROM m WHERE decided_at IS NULL),
   'approved',(SELECT count(*) FROM h WHERE approved),'approvedStraightThrough',(SELECT count(*) FROM h WHERE approved AND NOT manual))) INTO r;
 RETURN r;
END $$;

-- KPI-03: approved opening requests activated without remediation; KPI-05: unbalanced batches and duplicate executions.
CREATE FUNCTION core.kpi_facts(p_window jsonb) RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE w_from timestamptz:=(p_window->>'from')::timestamptz;w_to timestamptz:=(p_window->>'to')::timestamptz;accounts jsonb;journal jsonb;BEGIN
 IF w_from IS NULL OR w_to IS NULL OR w_from>=w_to THEN RAISE EXCEPTION 'KPI window required' USING ERRCODE='22023'; END IF;
 SELECT jsonb_build_object('approved',count(*),
   'activatedWithoutRemediation',count(*) FILTER (WHERE a.state='ACTIVE' AND NOT EXISTS(SELECT 1 FROM core.opening_revisions o WHERE o.account_id=r.id)),
   'remediated',count(*) FILTER (WHERE EXISTS(SELECT 1 FROM core.opening_revisions o WHERE o.account_id=r.id)),
   'notActive',count(*) FILTER (WHERE a.state<>'ACTIVE'))
  INTO accounts FROM core.account_registry r JOIN core.ledger_accounts a ON a.id=r.id WHERE r.created_at>=w_from AND r.created_at<w_to;
 WITH b AS (SELECT id,operation_id,posting_kind FROM core.journal_batches WHERE created_at>=w_from AND created_at<w_to),
 u AS (SELECT b.id FROM b JOIN core.journal_entries e ON e.batch_id=b.id GROUP BY b.id HAVING sum(e.delta::numeric)<>0),
 d AS (SELECT operation_id FROM core.journal_batches WHERE posting_kind IN ('INTERNAL_PAYMENT','EXTERNAL_PAYMENT','ATM_WITHDRAWAL','BATCH_CREDIT','LIQUIDITY_PREFUNDING')
   AND operation_id IN (SELECT operation_id FROM b) GROUP BY operation_id HAVING count(*)>1)
 SELECT jsonb_build_object('batches',(SELECT count(*) FROM b),'unbalanced',(SELECT count(*) FROM u),'duplicateExecutions',(SELECT count(*) FROM d)) INTO journal;
 RETURN jsonb_build_object('accounts',accounts,'journal',journal);
END $$;

-- KPI-04: confirmed payment intents (customer, control and funding outcomes excluded; success = settled within the SLA);
-- KPI-08: route-policy decisions.
CREATE FUNCTION payments.kpi_facts(p_window jsonb) RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,payments AS $$
DECLARE w_from timestamptz:=(p_window->>'from')::timestamptz;w_to timestamptz:=(p_window->>'to')::timestamptz;w_at timestamptz:=(p_window->>'at')::timestamptz;
 sla interval:=interval '300 seconds';outcomes jsonb;decisions jsonb;BEGIN
 IF w_from IS NULL OR w_to IS NULL OR w_at IS NULL OR w_from>=w_to THEN RAISE EXCEPTION 'KPI window required' USING ERRCODE='22023'; END IF;
 WITH c AS (SELECT i.id,i.state,i.reason_code,i.confirmed_at,i.updated_at,
   EXISTS(SELECT 1 FROM payments.rail_receipts x WHERE x.payment_id=i.id AND x.document->'body'->>'status'='REJECTED') AS provider_rejected
  FROM payments.intents i WHERE i.confirmed_at>=w_from AND i.confirmed_at<w_to),
 e AS (SELECT * FROM c WHERE state IN ('CANCELLED','EXPIRED','BLOCKED') OR (state='DECLINED' AND NOT provider_rejected)),
 v AS (SELECT * FROM c WHERE id NOT IN (SELECT id FROM e) AND (state='SETTLED' OR state='DECLINED' OR confirmed_at+sla<=w_at))
 SELECT jsonb_build_object('slaSeconds',300,'confirmed',(SELECT count(*) FROM c),'excluded',(SELECT count(*) FROM e),'mature',(SELECT count(*) FROM v),
   'settledWithinSla',(SELECT count(*) FROM v WHERE state='SETTLED' AND updated_at<=confirmed_at+sla),
   'providerFailures',(SELECT count(*) FROM v WHERE state='DECLINED' AND provider_rejected),
   'bankFailures',(SELECT count(*) FROM v WHERE NOT (state='SETTLED' AND updated_at<=confirmed_at+sla) AND NOT (state='DECLINED' AND provider_rejected)))
  INTO outcomes;
 SELECT jsonb_build_object('decisions',count(*),'distinct',count(*) FILTER (WHERE c.proposed_person IS NOT NULL AND x.decided_person IS NOT NULL AND c.proposed_person<>x.decided_person))
  INTO decisions FROM payments.route_policy_changes c JOIN payments.route_policy_decisions x ON x.change_id=c.id WHERE x.decided_at>=w_from AND x.decided_at<w_to;
 RETURN jsonb_build_object('payments',outcomes,'makerChecker',jsonb_build_object('payments.route_policy_decisions',decisions));
END $$;

-- KPI-06: reconciliation differences from runs in the window that have an owned case; KPI-08: liquidity decisions.
CREATE FUNCTION finance.kpi_facts(p_window jsonb) RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,finance AS $$
DECLARE w_from timestamptz:=(p_window->>'from')::timestamptz;w_to timestamptz:=(p_window->>'to')::timestamptz;differences jsonb;policies jsonb;actions jsonb;BEGIN
 IF w_from IS NULL OR w_to IS NULL OR w_from>=w_to THEN RAISE EXCEPTION 'KPI window required' USING ERRCODE='22023'; END IF;
 WITH i AS (SELECT x.case_id FROM finance.reconciliation_issues x JOIN finance.reconciliation_runs r ON r.id=x.run_id WHERE r.created_at>=w_from AND r.created_at<w_to
  UNION ALL SELECT x.case_id FROM finance.credit_reconciliation_issues x JOIN finance.credit_reconciliation_runs r ON r.id=x.run_id WHERE r.created_at>=w_from AND r.created_at<w_to
  UNION ALL SELECT x.case_id FROM finance.group_reconciliation_issues x JOIN finance.group_reconciliation_runs r ON r.id=x.run_id WHERE r.created_at>=w_from AND r.created_at<w_to)
 SELECT jsonb_build_object('differences',count(*),'withCase',count(*) FILTER (WHERE case_id IS NOT NULL)) INTO differences FROM i;
 SELECT jsonb_build_object('decisions',count(*),'distinct',count(*) FILTER (WHERE p.proposed_person IS NOT NULL AND x.decided_person IS NOT NULL AND p.proposed_person<>x.decided_person))
  INTO policies FROM finance.liquidity_policies p JOIN finance.liquidity_policy_decisions x ON x.version=p.version WHERE x.decided_at>=w_from AND x.decided_at<w_to;
 SELECT jsonb_build_object('decisions',count(*),'distinct',count(*) FILTER (WHERE c.maker_person IS NOT NULL AND x.checker_person IS NOT NULL AND c.maker_person<>x.checker_person))
  INTO actions FROM finance.liquidity_action_confirmations c JOIN finance.liquidity_action_decisions x ON x.action_id=c.action_id WHERE x.decided_at>=w_from AND x.decided_at<w_to;
 RETURN jsonb_build_object('reconciliation',differences,'makerChecker',jsonb_build_object('finance.liquidity_policy_decisions',policies,'finance.liquidity_action_decisions',actions));
END $$;

-- KPI-08: approved privileged changes.
CREATE FUNCTION controls.kpi_facts(p_window jsonb) RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
DECLARE w_from timestamptz:=(p_window->>'from')::timestamptz;w_to timestamptz:=(p_window->>'to')::timestamptz;decisions jsonb;BEGIN
 IF w_from IS NULL OR w_to IS NULL OR w_from>=w_to THEN RAISE EXCEPTION 'KPI window required' USING ERRCODE='22023'; END IF;
 SELECT jsonb_build_object('decisions',count(*),'distinct',count(*) FILTER (WHERE maker_person IS NOT NULL AND checker_person IS NOT NULL AND maker_person<>checker_person))
  INTO decisions FROM controls.change_proposals WHERE state='APPROVED' AND created_at>=w_from AND created_at<w_to;
 RETURN jsonb_build_object('makerChecker',jsonb_build_object('controls.change_proposals',decisions));
END $$;

-- ===================== data's composition =====================

-- p_facts: the owners' merged kpi_facts for [p_from, p_to) at p_at.
CREATE FUNCTION analytics.kpi_compute(p_from timestamptz,p_to timestamptz,p_at timestamptz,p_facts jsonb) RETURNS jsonb LANGUAGE plpgsql STABLE SET search_path=pg_catalog AS $$
DECLARE o jsonb:=p_facts->'onboarding';ac jsonb:=p_facts->'accounts';j jsonb:=p_facts->'journal';pm jsonb:=p_facts->'payments';rc jsonb:=p_facts->'reconciliation';mc jsonb:=p_facts->'makerChecker';
 k1 jsonb;k2 jsonb;k3 jsonb;k4 jsonb;k5 jsonb;k6 jsonb;k7 jsonb;k8 jsonb;bad bigint;dup bigint;src text;made bigint:=0;two bigint:=0;sources text[];BEGIN
 IF jsonb_typeof(o) IS DISTINCT FROM 'object' OR jsonb_typeof(ac) IS DISTINCT FROM 'object' OR jsonb_typeof(j) IS DISTINCT FROM 'object'
  OR jsonb_typeof(pm) IS DISTINCT FROM 'object' OR jsonb_typeof(rc) IS DISTINCT FROM 'object' OR jsonb_typeof(mc) IS DISTINCT FROM 'object'
  OR (SELECT count(*) FROM jsonb_object_keys(mc))<>4
  OR EXISTS(SELECT 1 FROM jsonb_each(mc) x WHERE jsonb_typeof(x.value) IS DISTINCT FROM 'object' OR coalesce(x.value->>'decisions','') !~ '^[0-9]+$' OR coalesce(x.value->>'distinct','') !~ '^[0-9]+$')
 THEN RAISE EXCEPTION 'KPI facts of every owner required' USING ERRCODE='22023'; END IF;
 -- KPI-08's four maker/checker sources (controls' change proposals, payments' route policies, finance's liquidity
 -- policies and actions) are named by their owners in their facts.
 sources:=ARRAY(SELECT k FROM jsonb_object_keys(mc) k ORDER BY k);
 k1:=analytics.kpi_entry('KPI-01','Submitted applications decided (approved or declined) within 24 hours of first submission, divided by submitted applications',
   (o->>'decidedWithin24h')::bigint,(o->>'mature')::bigint,0.90,
   jsonb_build_object('exclusions',jsonb_build_object('immatureUnder24h',(o->>'submitted')::bigint-(o->>'mature')::bigint),
    'breakdown',jsonb_build_object('manualReview',(o->>'manualReview')::bigint,'abandoned',(o->>'abandoned')::bigint,'undecidedAfter24h',(o->>'undecidedAfter24h')::bigint)));
 k2:=analytics.kpi_entry('KPI-02','Approved applications with no manual review or information request, divided by approved applications',
   (o->>'approvedStraightThrough')::bigint,(o->>'approved')::bigint,0.80,jsonb_build_object('segments',jsonb_build_object('riskTier','NOT_RECORDED_LOCALLY')));
 k3:=analytics.kpi_entry('KPI-03','Approved opening requests activated without remediation (no opening revision), divided by approved opening requests',
   (ac->>'activatedWithoutRemediation')::bigint,(ac->>'approved')::bigint,0.99,
   jsonb_build_object('breakdown',jsonb_build_object('remediated',(ac->>'remediated')::bigint,'notActive',(ac->>'notActive')::bigint)));
 k4:=analytics.kpi_entry('KPI-04','Valid, funded, approved payment instructions settled within the SLA, divided by such instructions',
   (pm->>'settledWithinSla')::bigint,(pm->>'mature')::bigint,0.995,
   jsonb_build_object('slaSeconds',(pm->>'slaSeconds')::bigint,'slaBasis','LOCAL_ASSUMED_PENDING_DEC-04',
    'exclusions',jsonb_build_object('customerControlOrFunding',(pm->>'excluded')::bigint,'immatureWithinSla',(pm->>'confirmed')::bigint-(pm->>'excluded')::bigint-(pm->>'mature')::bigint),
    'breakdown',jsonb_build_object('providerFailures',(pm->>'providerFailures')::bigint,'bankFailures',(pm->>'bankFailures')::bigint)));
 bad:=(j->>'unbalanced')::bigint;dup:=(j->>'duplicateExecutions')::bigint;
 k5:=jsonb_build_object('code','KPI-05','definition','Duplicate economic executions or unbalanced committed journal batches caused by the bank (count)',
   'value',(bad+dup)::text,'target','0','meetsTarget',bad+dup=0,'status','MEASURED_LOCAL','denominator',(j->>'batches')::bigint,
   'breakdown',jsonb_build_object('unbalanced',bad,'duplicateExecutions',dup));
 k6:=analytics.kpi_entry('KPI-06','Reconciliation differences assigned an owned exception case, divided by reconciliation differences',
   (rc->>'withCase')::bigint,(rc->>'differences')::bigint,1,jsonb_build_object('deadline','BUSINESS_DAY_DEADLINE_PENDING_DEC-04'));
 -- KPI-07: a sampled human review of journeys; not computable from records.
 k7:=jsonb_build_object('code','KPI-07','definition','Sampled journeys showing current state, next action and correct balance semantics','numerator',NULL,'denominator',NULL,
  'value',NULL,'target','1','meetsTarget',NULL,'status','MANUAL_SAMPLE_REQUIRED');
 FOREACH src IN ARRAY sources LOOP
  made:=made+(mc->src->>'decisions')::bigint;two:=two+(mc->src->>'distinct')::bigint;
 END LOOP;
 k8:=analytics.kpi_entry('KPI-08','Privileged changes and risk decisions with two attributable, distinct people, divided by such decisions',
   two,made,1,jsonb_build_object('sources',to_jsonb(sources)));
 RETURN jsonb_build_object('definitionsVersion','kpi-v1','windowFrom',analytics.utc(p_from),'windowTo',analytics.utc(p_to),'computedAt',analytics.utc(p_at),
  'evidence','LOCAL_SYNTHETIC_NOT_PRODUCTION_OUTCOMES','targetsRatification','PENDING_DEC-07_DEC-12','kpis',jsonb_build_array(k1,k2,k3,k4,k5,k6,k7,k8));
END $$;

-- p_facts: the owners' merged kpi_facts, plus "at", the time they were computed for (within five minutes of now).
CREATE FUNCTION analytics.kpi_snapshot(p_actor jsonb,p_person uuid,p_from timestamptz,p_to timestamptz,p_facts jsonb) RETURNS jsonb LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog AS $$
DECLARE d jsonb;s analytics.kpi_snapshots;facts_at timestamptz;BEGIN
 PERFORM analytics.require(p_actor,p_person,ARRAY['data_steward','finance_approver','finance_adjuster','product_approver']);
 IF p_from IS NULL OR p_to IS NULL OR p_from>=p_to OR p_to-p_from>interval '93 days' OR p_to>clock_timestamp()+interval '1 day' THEN
  RAISE EXCEPTION 'KPI window must be at most 93 days' USING ERRCODE='22023'; END IF;
 facts_at:=(p_facts->>'at')::timestamptz;
 IF facts_at IS NULL OR abs(extract(epoch FROM clock_timestamp()-facts_at))>300 THEN RAISE EXCEPTION 'Current KPI facts required' USING ERRCODE='22023'; END IF;
 d:=analytics.kpi_compute(p_from,p_to,facts_at,p_facts);
 INSERT INTO analytics.kpi_snapshots VALUES(gen_random_uuid(),'kpi-v1',p_from,p_to,d,encode(sha256(convert_to(data.canonical(d),'UTF8')),'hex'),p_actor,p_person,clock_timestamp())
  RETURNING * INTO s;
 PERFORM analytics.audit(p_actor,p_person,'analytics.kpi-snapshot',s.id::text,'RECORDED','KPI_V1');
 RETURN analytics.kpi_snapshot_document(s);
END $$;

-- ===================== retired signatures =====================

CREATE OR REPLACE FUNCTION analytics.kpi_compute(p_from timestamptz,p_to timestamptz,p_at timestamptz) RETURNS jsonb LANGUAGE plpgsql STABLE SET search_path=pg_catalog AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the owners'' KPI facts (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION analytics.kpi_snapshot(p_actor jsonb,p_person uuid,p_from timestamptz,p_to timestamptz) RETURNS jsonb LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the owners'' KPI facts (P5)' USING ERRCODE='0A000'; END $$;
REVOKE ALL ON FUNCTION analytics.kpi_compute(timestamptz,timestamptz,timestamptz),analytics.kpi_snapshot(jsonb,uuid,timestamptz,timestamptz) FROM PUBLIC,bank_data;

REVOKE ALL ON FUNCTION journeys.kpi_facts(jsonb),core.kpi_facts(jsonb),payments.kpi_facts(jsonb),finance.kpi_facts(jsonb),controls.kpi_facts(jsonb),
 analytics.kpi_compute(timestamptz,timestamptz,timestamptz,jsonb),analytics.kpi_snapshot(jsonb,uuid,timestamptz,timestamptz,jsonb) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION journeys.kpi_facts(jsonb) TO bank_journeys;
GRANT EXECUTE ON FUNCTION core.kpi_facts(jsonb) TO bank_core;
GRANT EXECUTE ON FUNCTION payments.kpi_facts(jsonb) TO bank_payments;
GRANT EXECUTE ON FUNCTION finance.kpi_facts(jsonb) TO bank_finance;
GRANT EXECUTE ON FUNCTION controls.kpi_facts(jsonb) TO bank_controls;
GRANT EXECUTE ON FUNCTION analytics.kpi_snapshot(jsonb,uuid,timestamptz,timestamptz,jsonb) TO bank_data;
