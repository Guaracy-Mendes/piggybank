-- P5 step 5E (ADR 0003): data's quality checks compare the owners' facts with data's own projections.
--
-- data.quality_findings read core's journal, registry and outbox, payments' submissions and breaks, and every
-- schema's outbox. Now each owner reports its own facts with its own role, and data receives them as one parameter
-- (p_facts = {"ledger", "payments", "outbox"}):
--  * ledger: core.quality_facts(since, accounts): customer-account journal batches since the window start (oldest
--    first, at most 5000), whether each batch's event was published, the newest journal time, and which of data's
--    candidate accounts are registered (GET /internal/v1/ledger/quality-facts);
--  * payments: payments.quality_facts(): the 100 oldest open submissions and the 100 oldest open breaks
--    (GET /internal/v1/payments/quality-facts);
--  * outbox: every module's undelivered count and oldest age, from each service's operations facts.
-- data.quality_candidates() says what the ledger is asked about. Missing facts are refused, never assumed.
-- A projection repair rebuilds the rows from the ledger's repair source (core.journal_repair_source, GET
-- /internal/v1/ledger/journal-batches/{id}/repair-source) instead of reading the journal.
-- Case writes and case states in controls remain (step 5F).

-- ===================== owners' facts =====================

CREATE FUNCTION core.quality_facts(p_since timestamptz,p_accounts uuid[]) RETURNS jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,core AS $$
BEGIN
 IF p_since IS NULL THEN RAISE EXCEPTION 'Window start required' USING ERRCODE='22023'; END IF;
 IF coalesce(cardinality(p_accounts),0)>100 THEN RAISE EXCEPTION 'At most 100 accounts' USING ERRCODE='22023'; END IF;
 RETURN jsonb_build_object('asOf',to_char(clock_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),
  'newestJournalAt',(SELECT to_char(max(created_at) AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"') FROM core.journal_batches),
  'batches',coalesce((SELECT jsonb_agg(jsonb_build_object('batchId',j.id,'operationId',j.operation_id,'postingKind',j.posting_kind,
     'postedAt',to_char(j.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),
     'eventPublished',EXISTS(SELECT 1 FROM core.outbox o WHERE o.aggregate_id=j.id AND o.delivered_at IS NOT NULL)) ORDER BY j.created_at,j.id)
   FROM (SELECT * FROM core.journal_batches b WHERE b.created_at>p_since
     AND EXISTS(SELECT 1 FROM core.journal_entries e JOIN core.account_registry a ON a.id=e.account_id WHERE e.batch_id=b.id) ORDER BY b.created_at,b.id LIMIT 5000) j),'[]'::jsonb),
  'registeredAccounts',coalesce((SELECT jsonb_agg(id ORDER BY id) FROM core.account_registry WHERE id=ANY(coalesce(p_accounts,'{}'::uuid[]))),'[]'::jsonb));
END $$;

CREATE FUNCTION core.journal_repair_source(p_batch uuid) RETURNS jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE j core.journal_batches;BEGIN
 SELECT * INTO j FROM core.journal_batches WHERE id=p_batch;IF NOT FOUND THEN RAISE EXCEPTION 'Journal batch unavailable' USING ERRCODE='P0002'; END IF;
 RETURN jsonb_build_object('batchId',j.id,'operationId',j.operation_id,'businessDate',j.business_date,'postingKind',j.posting_kind,'originalBatchId',j.original_batch,
  'entries',coalesce((SELECT jsonb_agg(jsonb_build_object('accountId',e.account_id,'deltaMinor',e.delta::text) ORDER BY e.account_id) FROM core.journal_entries e WHERE e.batch_id=j.id),'[]'::jsonb),
  'originEvent',(SELECT event_id FROM core.outbox WHERE aggregate_id=p_batch AND document->>'eventType'='journal.batch-posted'));
END $$;

CREATE FUNCTION payments.quality_facts() RETURNS jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,payments AS $$
BEGIN
 RETURN jsonb_build_object(
  'submissions',coalesce((SELECT jsonb_agg(x.v ORDER BY x.at) FROM (SELECT s.created_at at,jsonb_build_object('paymentId',s.payment_id,'instructionId',s.instruction_id,'lastStatus',s.last_status,'attempts',s.attempts,
     'inquiries',s.inquiries,'createdAt',to_char(s.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"')) v
    FROM payments.rail_submissions s JOIN payments.intents i ON i.id=s.payment_id WHERE i.state NOT IN ('SETTLED','DECLINED','EXPIRED','BLOCKED') ORDER BY s.created_at LIMIT 100) x),'[]'::jsonb),
  'breaks',coalesce((SELECT jsonb_agg(x.v ORDER BY x.at) FROM (SELECT b.first_seen_at at,jsonb_build_object('breakId',b.id,'paymentId',b.payment_id,'code',b.code,
     'firstSeenAt',to_char(b.first_seen_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),'caseId',b.case_id) v
    FROM payments.reconciliation_breaks b WHERE b.state='OPEN' ORDER BY b.first_seen_at LIMIT 100) x),'[]'::jsonb));
END $$;

-- ===================== data =====================

-- What data asks the ledger about: the window start and transaction accounts that have no account view yet.
CREATE FUNCTION data.quality_candidates() RETURNS jsonb
LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 SELECT jsonb_build_object('since',data.utc_text(clock_timestamp()-interval '7 days'),
  'accounts',coalesce((SELECT jsonb_agg(a ORDER BY a) FROM (SELECT DISTINCT t.account_id a FROM data.transaction_views t
    WHERE t.recorded_at<=clock_timestamp()-data.threshold('BROKEN_REFERENCE') AND NOT EXISTS(SELECT 1 FROM data.account_views v WHERE v.account_id=t.account_id) ORDER BY 1 LIMIT 100) x),'[]'::jsonb)) $$;

CREATE FUNCTION data.require_quality_facts(p_facts jsonb) RETURNS void LANGUAGE plpgsql IMMUTABLE SET search_path=pg_catalog AS $$ BEGIN
 IF jsonb_typeof(p_facts->'ledger'->'batches')<>'array' OR jsonb_typeof(p_facts->'ledger'->'registeredAccounts')<>'array'
  OR jsonb_typeof(p_facts->'payments'->'submissions')<>'array' OR jsonb_typeof(p_facts->'payments'->'breaks')<>'array'
  OR jsonb_typeof(p_facts->'outbox')<>'object' THEN RAISE EXCEPTION 'Owner quality facts required' USING ERRCODE='22023'; END IF;
END $$;

CREATE FUNCTION data.quality_findings(p_facts jsonb) RETURNS TABLE(check_code text,subject text,observation jsonb)
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
#variable_conflict use_column
DECLARE oldest timestamptz;BEGIN
 PERFORM data.require_quality_facts(p_facts);
 RETURN QUERY SELECT 'MISSING_FINANCIAL_EVENT',b->>'batchId',jsonb_build_object('batchId',(b->>'batchId')::uuid,'operationId',(b->>'operationId')::uuid,'postingKind',b->>'postingKind',
   'postedAt',data.utc_text((b->>'postedAt')::timestamptz),'eventPublished',(b->>'eventPublished')::boolean)
  FROM jsonb_array_elements(p_facts->'ledger'->'batches') b WHERE (b->>'postedAt')::timestamptz<=clock_timestamp()-data.threshold('MISSING_FINANCIAL_EVENT')
   AND (b->>'postedAt')::timestamptz>clock_timestamp()-interval '7 days' AND NOT EXISTS(SELECT 1 FROM data.transaction_views t WHERE t.batch_id=(b->>'batchId')::uuid)
  ORDER BY (b->>'postedAt')::timestamptz LIMIT 100;
 RETURN QUERY SELECT 'QUARANTINED_EVENT',d.consumer||':'||d.event_id,jsonb_build_object('consumer',d.consumer,'eventId',d.event_id,'reason',d.reason,'eventType',d.document->>'eventType','aggregateId',d.document->>'aggregateId','quarantinedAt',data.utc_text(d.created_at))
  FROM data.dead_letters d WHERE d.state='PENDING' ORDER BY d.created_at LIMIT 100;
 RETURN QUERY SELECT 'BROKEN_REFERENCE',t.account_id::text,jsonb_build_object('accountId',t.account_id,'reason','TRANSACTION_WITHOUT_ACCOUNT_VIEW','exampleBatchId',min(t.batch_id::text))
  FROM data.transaction_views t WHERE t.recorded_at<=clock_timestamp()-data.threshold('BROKEN_REFERENCE') AND NOT EXISTS(SELECT 1 FROM data.account_views v WHERE v.account_id=t.account_id)
   AND t.account_id IN (SELECT (r#>>'{}')::uuid FROM jsonb_array_elements(p_facts->'ledger'->'registeredAccounts') r) GROUP BY t.account_id LIMIT 100;
 RETURN QUERY SELECT 'BROKEN_REFERENCE',v.account_id::text,jsonb_build_object('accountId',v.account_id,'reason','ACCOUNT_VIEW_WITHOUT_PARTY_REFERENCE','partyId',v.party_id)
  FROM data.account_views v WHERE v.recorded_at<=clock_timestamp()-data.threshold('BROKEN_REFERENCE') AND NOT EXISTS(SELECT 1 FROM data.master_refs m WHERE m.kind='PARTY' AND m.source_ref=v.party_id) LIMIT 100;
 SELECT min((b->>'postedAt')::timestamptz) INTO oldest FROM jsonb_array_elements(p_facts->'ledger'->'batches') b
  WHERE (b->>'postedAt')::timestamptz>clock_timestamp()-interval '7 days' AND NOT EXISTS(SELECT 1 FROM data.transaction_views t WHERE t.batch_id=(b->>'batchId')::uuid);
 IF oldest IS NOT NULL AND oldest<=clock_timestamp()-data.threshold('STALE_PROJECTION') THEN
  RETURN QUERY SELECT 'STALE_PROJECTION','data.transaction_views',jsonb_build_object('projection','data.transaction_views','oldestUnprojectedAt',data.utc_text(oldest),'lagSeconds',floor(extract(epoch FROM clock_timestamp()-oldest))::bigint,'objectiveSeconds',(SELECT q.seconds FROM data.quality_thresholds q WHERE q.check_code='STALE_PROJECTION'));
 END IF;
 RETURN QUERY SELECT 'UNDELIVERED_EVENTS',o.key,jsonb_build_object('module',o.key,'undelivered',(o.value->>'undelivered')::bigint,
   'oldestCreatedAt',data.utc_text(clock_timestamp()-make_interval(secs=>(o.value->>'oldestAgeSeconds')::bigint)),'lagSeconds',(o.value->>'oldestAgeSeconds')::bigint)
  FROM jsonb_each(p_facts->'outbox') o WHERE (o.value->>'oldestAgeSeconds') IS NOT NULL
   AND make_interval(secs=>(o.value->>'oldestAgeSeconds')::bigint)>=data.threshold('UNDELIVERED_EVENTS') ORDER BY o.key;
 RETURN QUERY SELECT 'PROVIDER_BACKLOG',s->>'paymentId',jsonb_build_object('paymentId',(s->>'paymentId')::uuid,'instructionId',s->'instructionId','lastStatus',s->'lastStatus','attempts',s->'attempts','inquiries',s->'inquiries',
   'createdAt',data.utc_text((s->>'createdAt')::timestamptz))
  FROM jsonb_array_elements(p_facts->'payments'->'submissions') s WHERE (s->>'createdAt')::timestamptz<=clock_timestamp()-data.threshold('PROVIDER_BACKLOG') ORDER BY (s->>'createdAt')::timestamptz LIMIT 100;
 RETURN QUERY SELECT 'RECONCILIATION_BREAK_AGED',b->>'breakId',jsonb_build_object('breakId',(b->>'breakId')::uuid,'paymentId',(b->>'paymentId')::uuid,'code',b->'code','firstSeenAt',data.utc_text((b->>'firstSeenAt')::timestamptz),'caseId',b->'caseId')
  FROM jsonb_array_elements(p_facts->'payments'->'breaks') b WHERE (b->>'firstSeenAt')::timestamptz<=clock_timestamp()-data.threshold('RECONCILIATION_BREAK_AGED') ORDER BY (b->>'firstSeenAt')::timestamptz LIMIT 100;
 RETURN QUERY SELECT 'NOTIFICATION_FAILED',x.id::text,jsonb_build_object('notificationId',x.id,'template',x.template,'channel',x.channel,'attempts',x.attempts,'lastError',x.last_error)
  FROM data.notifications x WHERE x.state='FAILED' AND NOT x.failure_acknowledged LIMIT 100;
END $$;

CREATE FUNCTION data.quality_scan(p_facts jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
DECLARE f record;a data.quality_alerts;opened integer:=0;cleared integer:=0;target uuid;made uuid;seen text[]:='{}';
 actor jsonb:=jsonb_build_object('issuer','urn:piggybank:worker','subject','data-quality');BEGIN
 PERFORM pg_advisory_xact_lock(hashtextextended('data.quality-scan',0));
 FOR f IN SELECT * FROM data.quality_findings(p_facts) LOOP
  seen:=seen||(f.check_code||'|'||f.subject);
  SELECT * INTO a FROM data.quality_alerts WHERE check_code=f.check_code AND subject=f.subject AND state='OPEN';
  IF FOUND THEN
   UPDATE data.quality_alerts SET last_detected_at=clock_timestamp(),observation=f.observation WHERE id=a.id AND observation IS DISTINCT FROM f.observation;
  ELSE
   target:=gen_random_uuid();
   made:=controls.open_case('DATA',target,coalesce((f.observation->>'batchId')::uuid,(f.observation->>'accountId')::uuid,(f.observation->>'paymentId')::uuid,(f.observation->>'notificationId')::uuid,target),
     'data-operations',data.quality_next_action(f.check_code),CASE WHEN f.check_code IN ('MISSING_FINANCIAL_EVENT','STALE_PROJECTION','UNDELIVERED_EVENTS') THEN 'HIGH' ELSE 'MEDIUM' END,actor);
   INSERT INTO data.quality_alerts VALUES(target,f.check_code,f.subject,'OPEN',data.quality_next_action(f.check_code),f.observation,made,clock_timestamp(),clock_timestamp(),NULL,NULL,NULL,NULL);
   INSERT INTO data.quality_alert_history VALUES(target,1,'OPEN',f.observation,clock_timestamp());
   opened:=opened+1;
  END IF;
 END LOOP;
 FOR a IN SELECT * FROM data.quality_alerts WHERE state='OPEN' AND NOT ((check_code||'|'||subject)=ANY(seen)) LOOP
  UPDATE data.quality_alerts SET state='CLEARED',cleared_at=clock_timestamp() WHERE id=a.id;
  INSERT INTO data.quality_alert_history VALUES(a.id,(SELECT max(version)+1 FROM data.quality_alert_history WHERE alert_id=a.id),'CLEARED',a.observation,clock_timestamp());
  cleared:=cleared+1;
 END LOOP;
 RETURN jsonb_build_object('opened',opened,'cleared',cleared,'open',(SELECT count(*) FROM data.quality_alerts WHERE state='OPEN'));
END $$;

CREATE OR REPLACE FUNCTION data.acknowledge_quality_alert(p_actor jsonb,p_person uuid,p_alert uuid,p_note text) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
DECLARE a data.quality_alerts;BEGIN
 PERFORM data.require_staff(p_actor,p_person,ARRAY['data_steward']);
 SELECT * INTO a FROM data.quality_alerts WHERE id=p_alert FOR UPDATE;IF NOT FOUND THEN RAISE EXCEPTION 'Alert unavailable' USING ERRCODE='P0002'; END IF;
 IF a.acknowledged_at IS NOT NULL THEN RETURN jsonb_build_object('id',a.id,'acknowledged',false); END IF;
 IF length(trim(coalesce(p_note,''))) NOT BETWEEN 3 AND 500 THEN RAISE EXCEPTION 'Acknowledgement note required' USING ERRCODE='22023'; END IF;
 IF a.check_code='NOTIFICATION_FAILED' THEN
  -- The acknowledged failure is no longer a finding: clear this alert as the next scan would (P5 step 5E).
  UPDATE data.notifications SET failure_acknowledged=true WHERE id=a.subject::uuid;
  IF a.state='OPEN' THEN
   UPDATE data.quality_alerts SET state='CLEARED',cleared_at=clock_timestamp() WHERE id=a.id;
   INSERT INTO data.quality_alert_history VALUES(a.id,(SELECT max(version)+1 FROM data.quality_alert_history WHERE alert_id=a.id),'CLEARED',a.observation,clock_timestamp());
  END IF;
  SELECT * INTO a FROM data.quality_alerts WHERE id=p_alert;
 END IF;
 IF a.state='OPEN' THEN RAISE EXCEPTION 'Condition persists; repair the source first'; END IF;
 UPDATE data.quality_alerts SET acknowledged_by=p_person,acknowledged_at=clock_timestamp(),acknowledgement=trim(p_note) WHERE id=a.id;
 UPDATE controls.cases SET state='CLOSED',next_action='COMPLETE',owner_person=coalesce(owner_person,p_person),version=version+1,updated_at=clock_timestamp() WHERE id=a.case_id AND state<>'CLOSED';
 IF FOUND THEN
  INSERT INTO controls.case_actions VALUES(gen_random_uuid(),a.case_id,p_actor->>'issuer',p_actor->>'subject','data-quality.acknowledged','CONDITION_CLEARED',clock_timestamp());
  PERFORM controls.case_changed(a.case_id,p_actor,'case.closed');
 END IF;
 RETURN jsonb_build_object('id',a.id,'acknowledged',true);
END $$;

-- p_facts needs only the ledger part here (freshness).
CREATE FUNCTION data.quality_view(p_actor jsonb,p_person uuid,p_facts jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
DECLARE newest_journal timestamptz;newest_projection timestamptz;oldest timestamptz;BEGIN
 PERFORM data.require_staff(p_actor,p_person,ARRAY['data_steward','case_reviewer','case_approver','operations_replay']);
 IF jsonb_typeof(p_facts->'ledger'->'batches')<>'array' THEN RAISE EXCEPTION 'Ledger quality facts required' USING ERRCODE='22023'; END IF;
 newest_journal:=(p_facts->'ledger'->>'newestJournalAt')::timestamptz;
 SELECT max(recorded_at) INTO newest_projection FROM data.transaction_views;
 SELECT min((b->>'postedAt')::timestamptz) INTO oldest FROM jsonb_array_elements(p_facts->'ledger'->'batches') b
  WHERE (b->>'postedAt')::timestamptz>clock_timestamp()-interval '7 days' AND NOT EXISTS(SELECT 1 FROM data.transaction_views t WHERE t.batch_id=(b->>'batchId')::uuid);
 RETURN jsonb_build_object('asOf',data.utc_text(clock_timestamp()),
  'freshness',jsonb_build_object('projection','data.transaction_views','newestJournalAt',data.utc_text(newest_journal),'newestProjectedAt',data.utc_text(newest_projection),
   'oldestUnprojectedAt',data.utc_text(oldest),'lagSeconds',CASE WHEN oldest IS NULL THEN 0 ELSE floor(extract(epoch FROM clock_timestamp()-oldest))::bigint END,'objectiveSeconds',(SELECT seconds FROM data.quality_thresholds WHERE check_code='STALE_PROJECTION'),
   'status',CASE WHEN oldest IS NULL THEN 'CURRENT' WHEN oldest>clock_timestamp()-data.threshold('STALE_PROJECTION') THEN 'WITHIN_OBJECTIVE' ELSE 'STALE' END),
  'alerts',coalesce((SELECT jsonb_agg(jsonb_build_object('id',q.id,'checkCode',q.check_code,'subject',q.subject,'state',q.state,'nextAction',q.next_action,'observation',q.observation,'caseId',q.case_id,
    'caseState',c.state,'firstDetectedAt',data.utc_text(q.first_detected_at),'lastDetectedAt',data.utc_text(q.last_detected_at),'clearedAt',data.utc_text(q.cleared_at),'acknowledgedAt',data.utc_text(q.acknowledged_at),'acknowledgement',q.acknowledgement)
    ORDER BY (q.state='OPEN') DESC,q.first_detected_at DESC) FROM (SELECT * FROM data.quality_alerts ORDER BY (state='OPEN') DESC,first_detected_at DESC LIMIT 100) q JOIN controls.cases c ON c.id=q.case_id),'[]'::jsonb),
  'repairs',coalesce((SELECT jsonb_agg(jsonb_build_object('id',id,'batchId',batch_id,'rowsInserted',rows_inserted,'recordedAt',data.utc_text(recorded_at)) ORDER BY recorded_at DESC) FROM (SELECT * FROM data.projection_repairs ORDER BY recorded_at DESC LIMIT 20) r),'[]'::jsonb));
END $$;

-- p_source: core.journal_repair_source(batch) as the ledger returned it.
CREATE FUNCTION data.repair_projection(p_actor jsonb,p_person uuid,p_batch uuid,p_source jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
DECLARE origin uuid:=(p_source->>'originEvent')::uuid;n integer;target uuid:=gen_random_uuid();BEGIN
 PERFORM data.require_staff(p_actor,p_person,ARRAY['data_steward']);
 IF p_source->>'batchId' IS DISTINCT FROM p_batch::text OR jsonb_typeof(p_source->'entries')<>'array' THEN RAISE EXCEPTION 'Ledger repair source required' USING ERRCODE='22023'; END IF;
 IF origin IS NULL THEN RAISE EXCEPTION 'No durable journal event exists for this batch; investigate Core before repair'; END IF;
 INSERT INTO data.transaction_views(batch_id,account_id,operation_id,document,origin_event)
 SELECT p_batch,(e->>'accountId')::uuid,(p_source->>'operationId')::uuid,jsonb_build_object('batchId',p_batch,'accountId',(e->>'accountId')::uuid,
   'amount',jsonb_build_object('minorUnits',e->>'deltaMinor','currency',jsonb_build_object('code','TST','scale',2)),'businessDate',(p_source->>'businessDate')::date,
   'postingKind',p_source->>'postingKind','originalBatchId',(p_source->>'originalBatchId')::uuid,'status','POSTED','source','CORE_JOURNAL_REPAIR'),origin
 FROM jsonb_array_elements(p_source->'entries') e ON CONFLICT DO NOTHING;
 GET DIAGNOSTICS n=ROW_COUNT;
 INSERT INTO data.projection_repairs VALUES(target,p_batch,p_actor,p_person,n,origin,clock_timestamp());
 RETURN jsonb_build_object('repairId',target,'batchId',p_batch,'rowsInserted',n,'originEvent',origin);
END $$;

-- ===================== superseded signatures =====================

CREATE OR REPLACE FUNCTION data.quality_findings() RETURNS TABLE(check_code text,subject text,observation jsonb) LANGUAGE plpgsql STABLE SET search_path=pg_catalog,data AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the owners'' quality facts (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION data.quality_scan() RETURNS jsonb LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,data AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the owners'' quality facts (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION data.quality_view(p_actor jsonb,p_person uuid) RETURNS jsonb LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,data AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the ledger''s quality facts (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION data.repair_projection(p_actor jsonb,p_person uuid,p_batch uuid) RETURNS jsonb LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,data AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the ledger''s repair source (P5)' USING ERRCODE='0A000'; END $$;
REVOKE ALL ON FUNCTION data.quality_findings(),data.quality_scan(),data.quality_view(jsonb,uuid),data.repair_projection(jsonb,uuid,uuid) FROM PUBLIC,bank_data;

REVOKE ALL ON FUNCTION core.quality_facts(timestamptz,uuid[]),core.journal_repair_source(uuid),payments.quality_facts(),data.quality_candidates(),
 data.require_quality_facts(jsonb),data.quality_findings(jsonb),data.quality_scan(jsonb),data.quality_view(jsonb,uuid,jsonb),data.repair_projection(jsonb,uuid,uuid,jsonb) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION core.quality_facts(timestamptz,uuid[]),core.journal_repair_source(uuid) TO bank_core;
GRANT EXECUTE ON FUNCTION payments.quality_facts() TO bank_payments;
GRANT EXECUTE ON FUNCTION data.quality_candidates(),data.quality_scan(jsonb),data.quality_view(jsonb,uuid,jsonb),data.repair_projection(jsonb,uuid,uuid,jsonb) TO bank_data;
