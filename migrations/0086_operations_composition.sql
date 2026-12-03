-- owner: every module, and controls. Microservices P5 step 3 (ADR 0003), part C: the operations report, traces,
-- metrics and paging are composed from each owner's own facts instead of one controls function reading every schema.
--  * <schema>.operations_facts(): that schema's outbox and dead letters, plus its own gauges and report sections. Each
--    service serves the merge of its modules' facts (bank_platform::facts; internal API /internal/v1/<service>/
--    operations/facts), and each service's /metrics reports its own modules.
--  * <schema>.trace_facts(id): that schema's events (and, for core, payments and data, their records) for a durable
--    identifier (internal API /internal/v1/<service>/operations/trace/{id}).
--  * controls.operations_access checks the caller before anything is gathered; operations_snapshot and
--    operation_trace then compose what the caller collected. controls' own cases and alerts are always read here.
--  * page_tick receives data's open quality alerts (data.open_quality_alerts, internal API).
--  * metrics_snapshot, operations_counts and the old signatures refuse to run (expand-only).

CREATE FUNCTION platform.operations_facts() RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,platform AS $$
DECLARE n bigint;oldest timestamptz;dead bigint;BEGIN
 SELECT count(*),min(created_at) INTO n,oldest FROM platform.outbox WHERE delivered_at IS NULL;
 SELECT count(*) INTO dead FROM platform.dead_letters WHERE state='PENDING';
 RETURN jsonb_build_object('outbox',jsonb_build_object('platform',jsonb_build_object('undelivered',n,'oldestAgeSeconds',CASE WHEN oldest IS NULL THEN NULL ELSE floor(extract(epoch FROM clock_timestamp()-oldest))::bigint END)),
  'deadLetters',jsonb_build_object('platform',dead));
END $$;
REVOKE ALL ON FUNCTION platform.operations_facts() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION platform.operations_facts() TO bank_platform;

CREATE FUNCTION identity.operations_facts() RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,identity AS $$
DECLARE n bigint;oldest timestamptz;dead bigint;BEGIN
 SELECT count(*),min(created_at) INTO n,oldest FROM identity.outbox WHERE delivered_at IS NULL;
 SELECT count(*) INTO dead FROM identity.dead_letters WHERE state='PENDING';
 RETURN jsonb_build_object('outbox',jsonb_build_object('identity',jsonb_build_object('undelivered',n,'oldestAgeSeconds',CASE WHEN oldest IS NULL THEN NULL ELSE floor(extract(epoch FROM clock_timestamp()-oldest))::bigint END)),
  'deadLetters',jsonb_build_object('identity',dead));
END $$;
REVOKE ALL ON FUNCTION identity.operations_facts() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION identity.operations_facts() TO bank_identity;

CREATE FUNCTION core.operations_facts() RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE n bigint;oldest timestamptz;dead bigint;BEGIN
 SELECT count(*),min(created_at) INTO n,oldest FROM core.outbox WHERE delivered_at IS NULL;
 SELECT count(*) INTO dead FROM core.dead_letters WHERE state='PENDING';
 RETURN jsonb_build_object('outbox',jsonb_build_object('core',jsonb_build_object('undelivered',n,'oldestAgeSeconds',CASE WHEN oldest IS NULL THEN NULL ELSE floor(extract(epoch FROM clock_timestamp()-oldest))::bigint END)),
  'deadLetters',jsonb_build_object('core',dead))||jsonb_build_object('gauges',jsonb_build_object('journalBatches',(SELECT count(*) FROM core.journal_batches),
  'unbalancedBatches',(SELECT count(*) FROM (SELECT batch_id FROM core.journal_entries GROUP BY batch_id HAVING sum(delta::numeric)<>0) u)));
END $$;
REVOKE ALL ON FUNCTION core.operations_facts() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION core.operations_facts() TO bank_core;

CREATE FUNCTION controls.operations_facts() RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
DECLARE n bigint;oldest timestamptz;dead bigint;BEGIN
 SELECT count(*),min(created_at) INTO n,oldest FROM controls.outbox WHERE delivered_at IS NULL;
 SELECT count(*) INTO dead FROM controls.dead_letters WHERE state='PENDING';
 RETURN jsonb_build_object('outbox',jsonb_build_object('controls',jsonb_build_object('undelivered',n,'oldestAgeSeconds',CASE WHEN oldest IS NULL THEN NULL ELSE floor(extract(epoch FROM clock_timestamp()-oldest))::bigint END)),
  'deadLetters',jsonb_build_object('controls',dead))||jsonb_build_object('gauges',jsonb_build_object(
  'casesOpen',(SELECT count(*) FROM controls.cases WHERE state<>'CLOSED'),
  'casesOverdue',(SELECT count(*) FROM controls.cases WHERE state<>'CLOSED' AND deadline<clock_timestamp()),
  'monitoringAlertsOpen',(SELECT count(*) FROM controls.monitoring_alerts a JOIN controls.cases c ON c.id=a.case_id WHERE c.state<>'CLOSED'),
  'pagesUnacknowledged',(SELECT count(*) FROM controls.pages WHERE acknowledged_at IS NULL),
  'pagesUndelivered',(SELECT count(*) FROM controls.pages WHERE delivered_at IS NULL),
  'oldestUnacknowledgedPageSeconds',(SELECT coalesce(floor(extract(epoch FROM clock_timestamp()-min(opened_at))),0) FROM controls.pages WHERE acknowledged_at IS NULL)),
 'report',jsonb_build_object(
  'controls',jsonb_build_object(
   'pendingChecks',(SELECT count(*) FROM controls.check_requests WHERE state='PENDING'),
   'overdueChecks',(SELECT count(*) FROM controls.check_requests WHERE state='PENDING' AND deadline<clock_timestamp())),
  'cases',jsonb_build_object(
   'openByQueue',coalesce((SELECT jsonb_object_agg(queue,c) FROM (SELECT queue,count(*) c FROM controls.cases WHERE state<>'CLOSED' GROUP BY queue) x),'{}'::jsonb),
   'openByKind',coalesce((SELECT jsonb_object_agg(kind,c) FROM (SELECT kind,count(*) c FROM controls.cases WHERE state<>'CLOSED' GROUP BY kind) x),'{}'::jsonb),
   'overdue',(SELECT count(*) FROM controls.cases WHERE state<>'CLOSED' AND deadline<clock_timestamp()),
   'escalated',(SELECT count(*) FROM controls.cases WHERE state<>'CLOSED' AND escalated_at IS NOT NULL)),
  'monitoring',jsonb_build_object('openAlerts',(SELECT count(*) FROM controls.monitoring_alerts a JOIN controls.cases c ON c.id=a.case_id WHERE c.state<>'CLOSED'))));
END $$;
REVOKE ALL ON FUNCTION controls.operations_facts() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION controls.operations_facts() TO bank_controls;

CREATE FUNCTION journeys.operations_facts() RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,journeys AS $$
DECLARE n bigint;oldest timestamptz;dead bigint;BEGIN
 SELECT count(*),min(created_at) INTO n,oldest FROM journeys.outbox WHERE delivered_at IS NULL;
 SELECT count(*) INTO dead FROM journeys.dead_letters WHERE state='PENDING';
 RETURN jsonb_build_object('outbox',jsonb_build_object('journeys',jsonb_build_object('undelivered',n,'oldestAgeSeconds',CASE WHEN oldest IS NULL THEN NULL ELSE floor(extract(epoch FROM clock_timestamp()-oldest))::bigint END)),
  'deadLetters',jsonb_build_object('journeys',dead));
END $$;
REVOKE ALL ON FUNCTION journeys.operations_facts() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION journeys.operations_facts() TO bank_journeys;

CREATE FUNCTION payments.operations_facts() RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,payments AS $$
DECLARE n bigint;oldest timestamptz;dead bigint;BEGIN
 SELECT count(*),min(created_at) INTO n,oldest FROM payments.outbox WHERE delivered_at IS NULL;
 SELECT count(*) INTO dead FROM payments.dead_letters WHERE state='PENDING';
 RETURN jsonb_build_object('outbox',jsonb_build_object('payments',jsonb_build_object('undelivered',n,'oldestAgeSeconds',CASE WHEN oldest IS NULL THEN NULL ELSE floor(extract(epoch FROM clock_timestamp()-oldest))::bigint END)),
  'deadLetters',jsonb_build_object('payments',dead))||jsonb_build_object('gauges',jsonb_build_object('paymentsAwaiting',(SELECT count(*) FROM payments.intents WHERE state IN ('ACCEPTED','CONTROLS_PENDING','CONTROL_REVIEW'))),
 'report',jsonb_build_object('payments',jsonb_build_object(
   'intentsByState',coalesce((SELECT jsonb_object_agg(state,c) FROM (SELECT state,count(*) c FROM payments.intents WHERE state IN ('ACCEPTED','CONTROLS_PENDING','CONTROL_REVIEW') GROUP BY state) x),'{}'::jsonb),
   'submissionsAwaitingOutcome',(SELECT count(*) FROM payments.rail_submissions s JOIN payments.intents i ON i.id=s.payment_id WHERE i.state NOT IN ('SETTLED','DECLINED','EXPIRED','BLOCKED')),
   'openRecoveryRequests',(SELECT count(*) FROM payments.recovery_requests WHERE state<>'COMPLETED'),
   'openReconciliationBreaks',(SELECT count(*) FROM payments.reconciliation_breaks WHERE state='OPEN'))));
END $$;
REVOKE ALL ON FUNCTION payments.operations_facts() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION payments.operations_facts() TO bank_payments;

CREATE FUNCTION finance.operations_facts() RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,finance AS $$
DECLARE n bigint;oldest timestamptz;dead bigint;BEGIN
 SELECT count(*),min(created_at) INTO n,oldest FROM finance.outbox WHERE delivered_at IS NULL;
 SELECT count(*) INTO dead FROM finance.dead_letters WHERE state='PENDING';
 RETURN jsonb_build_object('outbox',jsonb_build_object('finance',jsonb_build_object('undelivered',n,'oldestAgeSeconds',CASE WHEN oldest IS NULL THEN NULL ELSE floor(extract(epoch FROM clock_timestamp()-oldest))::bigint END)),
  'deadLetters',jsonb_build_object('finance',dead))||jsonb_build_object('report',jsonb_build_object('finance',jsonb_build_object(
   'reconciliationIssues',(SELECT count(*) FROM finance.reconciliation_issues),
   'periodicIssues',(SELECT count(*) FROM finance.periodic_issues))));
END $$;
REVOKE ALL ON FUNCTION finance.operations_facts() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION finance.operations_facts() TO bank_finance;

CREATE FUNCTION documents.operations_facts() RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE n bigint;oldest timestamptz;dead bigint;BEGIN
 SELECT count(*),min(created_at) INTO n,oldest FROM documents.outbox WHERE delivered_at IS NULL;
 SELECT count(*) INTO dead FROM documents.dead_letters WHERE state='PENDING';
 RETURN jsonb_build_object('outbox',jsonb_build_object('documents',jsonb_build_object('undelivered',n,'oldestAgeSeconds',CASE WHEN oldest IS NULL THEN NULL ELSE floor(extract(epoch FROM clock_timestamp()-oldest))::bigint END)),
  'deadLetters',jsonb_build_object('documents',dead));
END $$;
REVOKE ALL ON FUNCTION documents.operations_facts() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION documents.operations_facts() TO bank_documents;

CREATE FUNCTION data.operations_facts() RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
DECLARE n bigint;oldest timestamptz;dead bigint;BEGIN
 SELECT count(*),min(created_at) INTO n,oldest FROM data.outbox WHERE delivered_at IS NULL;
 SELECT count(*) INTO dead FROM data.dead_letters WHERE state='PENDING';
 RETURN jsonb_build_object('outbox',jsonb_build_object('data',jsonb_build_object('undelivered',n,'oldestAgeSeconds',CASE WHEN oldest IS NULL THEN NULL ELSE floor(extract(epoch FROM clock_timestamp()-oldest))::bigint END)),
  'deadLetters',jsonb_build_object('data',dead))||jsonb_build_object('gauges',jsonb_build_object(
  'qualityAlertsOpen',(SELECT count(*) FROM data.quality_alerts WHERE state='OPEN'),
  'notificationsPending',(SELECT count(*) FROM data.notifications WHERE state='PENDING'),
  'notificationsFailed',(SELECT count(*) FROM data.notifications WHERE state='FAILED'),
  -- Ledger events data could not project; their delivery delay is the ledger's own outbox age.
  'projectionLagSeconds',(SELECT coalesce(floor(extract(epoch FROM clock_timestamp()-min(created_at))),0) FROM data.dead_letters WHERE consumer='data-core-v1' AND state='PENDING')),
 'report',jsonb_build_object(
  'dataQuality',jsonb_build_object('openAlerts',(SELECT count(*) FROM data.quality_alerts WHERE state='OPEN'),
   'openByCheck',coalesce((SELECT jsonb_object_agg(check_code,c) FROM (SELECT check_code,count(*) c FROM data.quality_alerts WHERE state='OPEN' GROUP BY check_code) x),'{}'::jsonb)),
  'notifications',coalesce((SELECT jsonb_object_agg(state,c) FROM (SELECT state,count(*) c FROM data.notifications GROUP BY state) x),'{}'::jsonb)));
END $$;
REVOKE ALL ON FUNCTION data.operations_facts() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION data.operations_facts() TO bank_data;

CREATE FUNCTION simulator.operations_facts() RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,simulator AS $$
DECLARE n bigint;oldest timestamptz;dead bigint;BEGIN
 SELECT count(*),min(created_at) INTO n,oldest FROM simulator.outbox WHERE delivered_at IS NULL;
 SELECT count(*) INTO dead FROM simulator.dead_letters WHERE state='PENDING';
 RETURN jsonb_build_object('outbox',jsonb_build_object('simulator',jsonb_build_object('undelivered',n,'oldestAgeSeconds',CASE WHEN oldest IS NULL THEN NULL ELSE floor(extract(epoch FROM clock_timestamp()-oldest))::bigint END)),
  'deadLetters',jsonb_build_object('simulator',dead));
END $$;
REVOKE ALL ON FUNCTION simulator.operations_facts() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION simulator.operations_facts() TO bank_simulator;

CREATE FUNCTION platform.trace_facts(p_id uuid) RETURNS jsonb LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog,platform AS $$
 SELECT jsonb_build_object('events',coalesce((SELECT jsonb_agg(jsonb_build_object('module','platform','eventId',o.event_id,'eventType',o.document->>'eventType','aggregateId',o.aggregate_id,'aggregateVersion',o.aggregate_version,'correlationId',o.document->>'correlationId','createdAt',o.created_at,'deliveredAt',o.delivered_at) ORDER BY o.created_at)
  FROM (SELECT * FROM platform.outbox WHERE aggregate_id=p_id OR document->>'correlationId'=p_id::text OR document->'data'->>'operationId'=p_id::text ORDER BY created_at LIMIT 50) o),'[]'::jsonb))
$$;
REVOKE ALL ON FUNCTION platform.trace_facts(uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION platform.trace_facts(uuid) TO bank_platform;

CREATE FUNCTION core.trace_facts(p_id uuid) RETURNS jsonb LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog,core AS $$
 SELECT jsonb_build_object('events',coalesce((SELECT jsonb_agg(jsonb_build_object('module','core','eventId',o.event_id,'eventType',o.document->>'eventType','aggregateId',o.aggregate_id,'aggregateVersion',o.aggregate_version,'correlationId',o.document->>'correlationId','createdAt',o.created_at,'deliveredAt',o.delivered_at) ORDER BY o.created_at)
  FROM (SELECT * FROM core.outbox WHERE aggregate_id=p_id OR document->>'correlationId'=p_id::text OR document->'data'->>'operationId'=p_id::text ORDER BY created_at LIMIT 50) o),'[]'::jsonb))||jsonb_build_object('journal',coalesce((SELECT jsonb_agg(jsonb_build_object('batchId',j.id,'operationId',j.operation_id,'postingKind',j.posting_kind,'businessDate',j.business_date,'originalBatchId',j.original_batch,'createdAt',to_char(j.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),
    'legs',(SELECT jsonb_agg(jsonb_build_object('accountId',e.account_id,'deltaMinor',e.delta::text) ORDER BY e.account_id) FROM core.journal_entries e WHERE e.batch_id=j.id)) ORDER BY j.created_at)
   FROM core.journal_batches j WHERE j.id=p_id OR j.operation_id=p_id OR j.original_batch=p_id),'[]'::jsonb))
$$;
REVOKE ALL ON FUNCTION core.trace_facts(uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION core.trace_facts(uuid) TO bank_core;

CREATE FUNCTION controls.trace_facts(p_id uuid) RETURNS jsonb LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
 SELECT jsonb_build_object('events',coalesce((SELECT jsonb_agg(jsonb_build_object('module','controls','eventId',o.event_id,'eventType',o.document->>'eventType','aggregateId',o.aggregate_id,'aggregateVersion',o.aggregate_version,'correlationId',o.document->>'correlationId','createdAt',o.created_at,'deliveredAt',o.delivered_at) ORDER BY o.created_at)
  FROM (SELECT * FROM controls.outbox WHERE aggregate_id=p_id OR document->>'correlationId'=p_id::text OR document->'data'->>'operationId'=p_id::text ORDER BY created_at LIMIT 50) o),'[]'::jsonb))
$$;
REVOKE ALL ON FUNCTION controls.trace_facts(uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION controls.trace_facts(uuid) TO bank_controls;

CREATE FUNCTION journeys.trace_facts(p_id uuid) RETURNS jsonb LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog,journeys AS $$
 SELECT jsonb_build_object('events',coalesce((SELECT jsonb_agg(jsonb_build_object('module','journeys','eventId',o.event_id,'eventType',o.document->>'eventType','aggregateId',o.aggregate_id,'aggregateVersion',o.aggregate_version,'correlationId',o.document->>'correlationId','createdAt',o.created_at,'deliveredAt',o.delivered_at) ORDER BY o.created_at)
  FROM (SELECT * FROM journeys.outbox WHERE aggregate_id=p_id OR document->>'correlationId'=p_id::text OR document->'data'->>'operationId'=p_id::text ORDER BY created_at LIMIT 50) o),'[]'::jsonb))
$$;
REVOKE ALL ON FUNCTION journeys.trace_facts(uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION journeys.trace_facts(uuid) TO bank_journeys;

CREATE FUNCTION payments.trace_facts(p_id uuid) RETURNS jsonb LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog,payments AS $$
 SELECT jsonb_build_object('events',coalesce((SELECT jsonb_agg(jsonb_build_object('module','payments','eventId',o.event_id,'eventType',o.document->>'eventType','aggregateId',o.aggregate_id,'aggregateVersion',o.aggregate_version,'correlationId',o.document->>'correlationId','createdAt',o.created_at,'deliveredAt',o.delivered_at) ORDER BY o.created_at)
  FROM (SELECT * FROM payments.outbox WHERE aggregate_id=p_id OR document->>'correlationId'=p_id::text OR document->'data'->>'operationId'=p_id::text ORDER BY created_at LIMIT 50) o),'[]'::jsonb))||jsonb_build_object('payment',(SELECT jsonb_build_object('paymentId',i.id,'state',i.state,'operationId',i.operation_id,'batchId',i.batch_id,'reasonCode',i.reason_code,'createdAt',to_char(i.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),
    'instructionId',(SELECT instruction_id FROM payments.rail_submissions WHERE payment_id=i.id),'providerStatus',(SELECT last_status FROM payments.rail_submissions WHERE payment_id=i.id),
    'receipts',(SELECT count(*) FROM payments.rail_receipts WHERE payment_id=i.id)) FROM payments.intents i WHERE i.id=p_id OR i.operation_id=p_id OR i.batch_id=p_id LIMIT 1))
$$;
REVOKE ALL ON FUNCTION payments.trace_facts(uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION payments.trace_facts(uuid) TO bank_payments;

CREATE FUNCTION finance.trace_facts(p_id uuid) RETURNS jsonb LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog,finance AS $$
 SELECT jsonb_build_object('events',coalesce((SELECT jsonb_agg(jsonb_build_object('module','finance','eventId',o.event_id,'eventType',o.document->>'eventType','aggregateId',o.aggregate_id,'aggregateVersion',o.aggregate_version,'correlationId',o.document->>'correlationId','createdAt',o.created_at,'deliveredAt',o.delivered_at) ORDER BY o.created_at)
  FROM (SELECT * FROM finance.outbox WHERE aggregate_id=p_id OR document->>'correlationId'=p_id::text OR document->'data'->>'operationId'=p_id::text ORDER BY created_at LIMIT 50) o),'[]'::jsonb))
$$;
REVOKE ALL ON FUNCTION finance.trace_facts(uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION finance.trace_facts(uuid) TO bank_finance;

CREATE FUNCTION documents.trace_facts(p_id uuid) RETURNS jsonb LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
 SELECT jsonb_build_object('events',coalesce((SELECT jsonb_agg(jsonb_build_object('module','documents','eventId',o.event_id,'eventType',o.document->>'eventType','aggregateId',o.aggregate_id,'aggregateVersion',o.aggregate_version,'correlationId',o.document->>'correlationId','createdAt',o.created_at,'deliveredAt',o.delivered_at) ORDER BY o.created_at)
  FROM (SELECT * FROM documents.outbox WHERE aggregate_id=p_id OR document->>'correlationId'=p_id::text OR document->'data'->>'operationId'=p_id::text ORDER BY created_at LIMIT 50) o),'[]'::jsonb))
$$;
REVOKE ALL ON FUNCTION documents.trace_facts(uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION documents.trace_facts(uuid) TO bank_documents;

CREATE FUNCTION data.trace_facts(p_id uuid) RETURNS jsonb LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
 SELECT jsonb_build_object('events',coalesce((SELECT jsonb_agg(jsonb_build_object('module','data','eventId',o.event_id,'eventType',o.document->>'eventType','aggregateId',o.aggregate_id,'aggregateVersion',o.aggregate_version,'correlationId',o.document->>'correlationId','createdAt',o.created_at,'deliveredAt',o.delivered_at) ORDER BY o.created_at)
  FROM (SELECT * FROM data.outbox WHERE aggregate_id=p_id OR document->>'correlationId'=p_id::text OR document->'data'->>'operationId'=p_id::text ORDER BY created_at LIMIT 50) o),'[]'::jsonb))||jsonb_build_object('notifications',coalesce((SELECT jsonb_agg(jsonb_build_object('id',n.id,'template',n.template,'state',n.state,'channel',n.channel)) FROM data.notifications n WHERE n.source_ref=p_id),'[]'::jsonb),
  'projectedBatches',coalesce((SELECT jsonb_agg(DISTINCT t.batch_id) FROM data.transaction_views t WHERE t.batch_id=p_id OR t.operation_id=p_id OR t.document->>'originalBatchId'=p_id::text),'[]'::jsonb))
$$;
REVOKE ALL ON FUNCTION data.trace_facts(uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION data.trace_facts(uuid) TO bank_data;

-- What staff may see of operations: the report ('SNAPSHOT') and traces ('TRACE'). Checked before gathering.
CREATE FUNCTION controls.operations_access(p_actor jsonb,p_person uuid,p_kind text) RETURNS void
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
BEGIN
 IF p_kind='SNAPSHOT' THEN PERFORM controls.require_staff(p_actor,p_person,ARRAY['case_reviewer','case_approver','operations_replay','payment_inquiry','finance_adjuster','finance_approver','data_steward']);
 ELSIF p_kind='TRACE' THEN PERFORM controls.require_staff(p_actor,p_person,ARRAY['case_reviewer','case_approver','operations_replay','payment_inquiry','data_steward']);
 ELSE RAISE EXCEPTION 'Unknown operations view' USING ERRCODE='22023'; END IF;
END $$;

-- p_facts: the merged operations facts of every module ({"outbox","deadLetters","gauges","report"}).
CREATE FUNCTION controls.operations_snapshot(p_actor jsonb,p_person uuid,p_facts jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
DECLARE counts jsonb;target uuid:=gen_random_uuid();stamp timestamptz:=clock_timestamp();BEGIN
 PERFORM controls.operations_access(p_actor,p_person,'SNAPSHOT');
 IF jsonb_typeof(p_facts)<>'object' OR jsonb_typeof(p_facts->'outbox')<>'object' OR jsonb_typeof(p_facts->'deadLetters')<>'object' OR jsonb_typeof(coalesce(p_facts->'report','{}'))<>'object'
 THEN RAISE EXCEPTION 'Invalid operations facts' USING ERRCODE='22023'; END IF;
 counts:=coalesce(p_facts->'report','{}'::jsonb)||jsonb_build_object('integrations',jsonb_build_object('outbox',p_facts->'outbox','deadLetters',p_facts->'deadLetters'));
 INSERT INTO controls.operations_snapshots VALUES(target,p_actor,p_person,stamp,counts,encode(sha256(convert_to(controls.canonical(counts),'UTF8')),'hex'),clock_timestamp());
 RETURN jsonb_build_object('id',target,'asOf',controls.utc_text(stamp),'counts',counts,'digest',encode(sha256(convert_to(controls.canonical(counts),'UTF8')),'hex'),
  'overdueCases',coalesce((SELECT jsonb_agg(jsonb_build_object('id',id,'kind',kind,'queue',queue,'severity',severity,'nextAction',next_action,'deadline',controls.utc_text(deadline)) ORDER BY deadline)
    FROM (SELECT * FROM controls.cases WHERE state<>'CLOSED' AND deadline<clock_timestamp() ORDER BY deadline LIMIT 20) c),'[]'::jsonb));
END $$;

-- p_parts: {"<module>": <module>.trace_facts(id)} for the traced modules other than controls.
CREATE FUNCTION controls.operation_trace(p_actor jsonb,p_person uuid,p_id uuid,p_parts jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
DECLARE s text;events jsonb:='[]';parts jsonb;projected jsonb;BEGIN
 PERFORM controls.operations_access(p_actor,p_person,'TRACE');
 IF jsonb_typeof(p_parts)<>'object' THEN RAISE EXCEPTION 'Invalid trace parts' USING ERRCODE='22023'; END IF;
 parts:=p_parts||jsonb_build_object('controls',controls.trace_facts(p_id));
 FOREACH s IN ARRAY ARRAY['platform','core','controls','journeys','payments','finance','documents','data'] LOOP
  events:=events||coalesce(parts->s->'events','[]'::jsonb);
 END LOOP;
 projected:=coalesce(parts->'data'->'projectedBatches','[]'::jsonb);
 RETURN jsonb_build_object('id',p_id,'asOf',controls.utc_text(clock_timestamp()),
  'journal',coalesce((SELECT jsonb_agg(j||jsonb_build_object('projected',projected @> jsonb_build_array(j->'batchId')) ORDER BY n) FROM jsonb_array_elements(coalesce(parts->'core'->'journal','[]'::jsonb)) WITH ORDINALITY AS x(j,n)),'[]'::jsonb),
  'payment',parts->'payments'->'payment',
  'events',events,
  'cases',coalesce((SELECT jsonb_agg(jsonb_build_object('caseId',c.id,'kind',c.kind,'state',c.state,'queue',c.queue,'nextAction',c.next_action) ORDER BY c.created_at) FROM controls.cases c WHERE c.resource_id=p_id OR c.origin_id=p_id OR c.id=p_id),'[]'::jsonb),
  'monitoring',coalesce((SELECT jsonb_agg(jsonb_build_object('alertId',a.id,'caseId',a.case_id,'anchorOperation',a.anchor_operation)) FROM controls.monitoring_alerts a WHERE a.anchor_operation=p_id OR a.trigger_operation=p_id OR a.account_id=p_id OR a.id=p_id),'[]'::jsonb),
  'notifications',coalesce(parts->'data'->'notifications','[]'::jsonb));
END $$;

-- data's open quality alerts, as paging needs them.
CREATE FUNCTION data.open_quality_alerts() RETURNS jsonb LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
 SELECT coalesce(jsonb_agg(jsonb_build_object('id',q.id,'caseId',q.case_id,'checkCode',q.check_code,'nextAction',q.next_action,'detectedAt',q.first_detected_at) ORDER BY q.first_detected_at,q.id),'[]'::jsonb)
 FROM data.quality_alerts q WHERE q.state='OPEN' $$;

-- p_quality: data.open_quality_alerts() as data returned it.
CREATE FUNCTION controls.page_tick(p_quality jsonb) RETURNS jsonb LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
DECLARE x record;target uuid;primary_on uuid;secondary_on uuid;opened integer:=0;escalated integer:=0;ack interval;BEGIN
 IF jsonb_typeof(p_quality)<>'array' THEN RAISE EXCEPTION 'Invalid quality alerts' USING ERRCODE='22023'; END IF;
 PERFORM pg_advisory_xact_lock(hashtextextended('controls.page-tick',0));
 SELECT make_interval(secs=>ack_seconds) INTO ack FROM controls.paging_policy;
 SELECT person_id INTO primary_on FROM controls.oncall_roster WHERE tier='PRIMARY' AND active;
 SELECT person_id INTO secondary_on FROM controls.oncall_roster WHERE tier='SECONDARY' AND active;
 FOR x IN
  SELECT 'DATA_QUALITY' AS kind,(q->>'id')::uuid AS source,c.id AS case_id,'HIGH' AS severity,
   'Data quality: '||lower(replace(q->>'checkCode','_',' '))||' — '||lower(replace(q->>'nextAction','_',' ')) AS summary,(q->>'detectedAt')::timestamptz AS detected
   FROM jsonb_array_elements(p_quality) q JOIN controls.cases c ON c.id=(q->>'caseId')::uuid WHERE c.severity IN ('HIGH','CRITICAL')
  UNION ALL
  SELECT 'MONITORING',a.id,a.case_id,'HIGH','Transaction monitoring alert needs investigation',a.created_at
   FROM controls.monitoring_alerts a JOIN controls.cases c ON c.id=a.case_id WHERE c.state<>'CLOSED'
  UNION ALL
  SELECT 'OVERDUE_CASE',c.id,c.id,'CRITICAL','Overdue '||lower(c.kind)||' case escalated in '||c.queue,c.escalated_at
   FROM controls.cases c WHERE c.state<>'CLOSED' AND c.escalated_at IS NOT NULL
 LOOP
  IF NOT EXISTS(SELECT 1 FROM controls.pages p WHERE p.source_kind=x.kind AND p.source_id=x.source) THEN
   target:=gen_random_uuid();
   INSERT INTO controls.pages(id,source_kind,source_id,case_id,severity,summary,detected_at,primary_person,delivered_at)
   VALUES(target,x.kind,x.source,x.case_id,x.severity,left(x.summary,200),x.detected,coalesce(primary_on,secondary_on),CASE WHEN coalesce(primary_on,secondary_on) IS NULL THEN NULL ELSE clock_timestamp() END);
   IF coalesce(primary_on,secondary_on) IS NOT NULL THEN
    INSERT INTO controls.page_deliveries(page_id,tier,person_id,channel) VALUES(target,CASE WHEN primary_on IS NULL THEN 'SECONDARY' ELSE 'PRIMARY' END,coalesce(primary_on,secondary_on),'SYNTHETIC_PAGER');
   END IF;
   opened:=opened+1;
  END IF;
 END LOOP;
 -- Unacknowledged after the policy window: escalate once to the secondary.
 FOR x IN SELECT * FROM controls.pages WHERE acknowledged_at IS NULL AND escalated_at IS NULL AND opened_at<=clock_timestamp()-ack ORDER BY opened_at FOR UPDATE LOOP
  IF secondary_on IS NOT NULL AND secondary_on IS DISTINCT FROM x.primary_person THEN
   UPDATE controls.pages SET escalated_at=clock_timestamp(),secondary_person=secondary_on,delivered_at=coalesce(delivered_at,clock_timestamp()) WHERE id=x.id;
   INSERT INTO controls.page_deliveries(page_id,tier,person_id,channel) VALUES(x.id,'SECONDARY',secondary_on,'SYNTHETIC_PAGER') ON CONFLICT DO NOTHING;
   escalated:=escalated+1;
  END IF;
 END LOOP;
 RETURN jsonb_build_object('opened',opened,'escalated',escalated);
END $$;

CREATE OR REPLACE FUNCTION controls.metrics_snapshot() RETURNS jsonb LANGUAGE plpgsql STABLE SET search_path=pg_catalog,controls AS $$
BEGIN RAISE EXCEPTION 'Superseded: each module reports its own operations_facts (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION controls.operations_counts() RETURNS jsonb LANGUAGE plpgsql STABLE SET search_path=pg_catalog,controls AS $$
BEGIN RAISE EXCEPTION 'Superseded: each module reports its own operations_facts (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION controls.operations_snapshot(p_actor jsonb,p_person uuid) RETURNS jsonb LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,controls AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the gathered operations facts (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION controls.operation_trace(p_actor jsonb,p_person uuid,p_id uuid) RETURNS jsonb LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,controls AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the gathered trace parts (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION controls.page_tick() RETURNS jsonb LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,controls AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass data''s open quality alerts (P5)' USING ERRCODE='0A000'; END $$;

REVOKE ALL ON FUNCTION controls.metrics_snapshot(),controls.operations_counts(),controls.operations_snapshot(jsonb,uuid),controls.operation_trace(jsonb,uuid,uuid),controls.page_tick()
 FROM PUBLIC,bank_controls;
REVOKE ALL ON FUNCTION controls.operations_access(jsonb,uuid,text),controls.operations_snapshot(jsonb,uuid,jsonb),controls.operation_trace(jsonb,uuid,uuid,jsonb),
 controls.page_tick(jsonb),data.open_quality_alerts() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION controls.operations_access(jsonb,uuid,text),controls.operations_snapshot(jsonb,uuid,jsonb),controls.operation_trace(jsonb,uuid,uuid,jsonb),
 controls.page_tick(jsonb) TO bank_controls;
GRANT EXECUTE ON FUNCTION data.open_quality_alerts() TO bank_data;
