-- P5 step 5G (ADR 0003): data's warehouse ingests, snapshots and audits without reading or writing other schemas.
--
--  * Account kinds: ingestion labelled each ledger entry with its account's kind from core.ledger_accounts. The
--    ledger's journal read and repair source now report each entry's account kind, and data keeps them
--    (data.account_kinds), filled by its journal projection and by repair. The migration copied every account's kind.
--  * Control totals: a snapshot compared the warehouse with core's journal entries for the business window. The
--    ledger now reports them (core.journal_totals, GET /internal/v1/ledger/journal-totals) and data passes them in.
--  * Audit: the warehouse appended its records to controls' audit chain directly. It now announces audit.recorded
--    (stream analytics), and controls appends the record, exactly once (queue controls-audit-v1). The append is
--    idempotent per record id, as before.
--  * Snapshot events use data.stage_event and data.canonical.

-- ===================== account kinds =====================

CREATE TABLE data.account_kinds(account_id uuid PRIMARY KEY,kind text NOT NULL CHECK(length(kind) BETWEEN 1 AND 40),recorded_at timestamptz NOT NULL DEFAULT clock_timestamp());

CREATE OR REPLACE FUNCTION core.journal_repair_source(p_batch uuid) RETURNS jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE j core.journal_batches;BEGIN
 SELECT * INTO j FROM core.journal_batches WHERE id=p_batch;IF NOT FOUND THEN RAISE EXCEPTION 'Journal batch unavailable' USING ERRCODE='P0002'; END IF;
 RETURN jsonb_build_object('batchId',j.id,'operationId',j.operation_id,'businessDate',j.business_date,'postingKind',j.posting_kind,'originalBatchId',j.original_batch,
  'entries',coalesce((SELECT jsonb_agg(jsonb_build_object('accountId',e.account_id,'accountKind',a.kind,'deltaMinor',e.delta::text) ORDER BY e.account_id) FROM core.journal_entries e JOIN core.ledger_accounts a ON a.id=e.account_id WHERE e.batch_id=j.id),'[]'::jsonb),
  'originEvent',(SELECT event_id FROM core.outbox WHERE aggregate_id=p_batch AND document->>'eventType'='journal.batch-posted'));
END $$;

CREATE OR REPLACE FUNCTION data.repair_projection(p_actor jsonb,p_person uuid,p_batch uuid,p_source jsonb) RETURNS jsonb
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
 INSERT INTO data.account_kinds(account_id,kind) SELECT (e->>'accountId')::uuid,e->>'accountKind' FROM jsonb_array_elements(p_source->'entries') e
  WHERE coalesce(e->>'accountKind','')<>'' ON CONFLICT DO NOTHING;
 INSERT INTO data.projection_repairs VALUES(target,p_batch,p_actor,p_person,n,origin,clock_timestamp());
 RETURN jsonb_build_object('repairId',target,'batchId',p_batch,'rowsInserted',n,'originEvent',origin);
END $$;

CREATE OR REPLACE FUNCTION analytics.candidates(p_dataset text,p_from timestamptz,p_to timestamptz,p_limit integer)
RETURNS TABLE(source_ref text,account_id uuid,recorded_at timestamptz,candidate jsonb) LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 SELECT 'transaction_views:'||t.batch_id||':'||t.account_id,t.account_id,t.recorded_at,
  jsonb_strip_nulls(jsonb_build_object('batchId',t.batch_id,'operationId',t.operation_id,'postingKind',t.document->>'postingKind','accountId',t.account_id,
   'accountKind',a.kind,'amountMinor',t.document->'amount'->>'minorUnits','currency',t.document->'amount'->'currency'->>'code',
   'businessDate',t.document->>'businessDate','originalBatchId',t.document->>'originalBatchId','productVersionId',v.product_version_id,
   'projectedAt',analytics.utc(t.recorded_at)))
 FROM data.transaction_views t LEFT JOIN data.account_kinds a ON a.account_id=t.account_id LEFT JOIN data.account_views v ON v.account_id=t.account_id
 WHERE p_dataset='ledger_entries' AND t.recorded_at>=p_from AND t.recorded_at<=p_to
 UNION ALL
 SELECT 'account_views:'||v.account_id||':v'||v.source_version,v.account_id,v.recorded_at,
  jsonb_build_object('accountId',v.account_id,'partyId',v.party_id,'productVersionId',v.product_version_id,'state',v.state,
   'sourceVersion',v.source_version::text,'sourceAsOf',analytics.utc(v.source_as_of),'debitBlocked',v.debit_blocked,'creditBlocked',v.credit_blocked)
 FROM data.account_views v WHERE p_dataset='account_states' AND v.recorded_at>=p_from AND v.recorded_at<=p_to
 ORDER BY 3 LIMIT p_limit $$;

-- ===================== control totals =====================

CREATE FUNCTION core.journal_totals(p_from date,p_to date) RETURNS jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE r record;BEGIN
 IF p_from IS NULL OR p_to IS NULL OR p_from>p_to OR p_to-p_from>92 THEN RAISE EXCEPTION 'Business window must be at most 92 days' USING ERRCODE='22023'; END IF;
 SELECT count(*) n,coalesce(sum(greatest(e.delta,0)),0) credit,coalesce(sum(greatest(-e.delta,0)),0) debit INTO r
  FROM core.journal_entries e JOIN core.journal_batches b ON b.id=e.batch_id WHERE b.business_date BETWEEN p_from AND p_to;
 RETURN jsonb_build_object('entries',r.n::text,'creditMinor',r.credit::text,'debitMinor',r.debit::text);
END $$;

-- p_core: core.journal_totals(p_from,p_to) as the ledger returned it.
CREATE FUNCTION analytics.create_snapshot(p_actor jsonb,p_person uuid,p_transform text,p_version integer,p_purpose text,p_from date,p_to date,p_core jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,analytics AS $$
DECLARE t analytics.transforms;p analytics.purposes;target uuid:=gen_random_uuid();denial text;cut bigint;mcut timestamptz;flags jsonb:='[]'::jsonb;
 inputs jsonb;marks jsonb;control jsonb;prev analytics.snapshots;explanation jsonb;digest text;i jsonb;missing integer;
 src record;inp record;exc record;outp record;e jsonb;BEGIN
 SELECT * INTO p FROM analytics.purposes WHERE code=p_purpose;IF NOT FOUND THEN RAISE EXCEPTION 'Unknown purpose' USING ERRCODE='22023'; END IF;
 SELECT * INTO t FROM analytics.transforms WHERE code=p_transform AND version=p_version;IF NOT FOUND THEN RAISE EXCEPTION 'Transform unavailable' USING ERRCODE='P0002'; END IF;
 IF p_from IS NULL OR p_to IS NULL OR p_from>p_to OR p_to-p_from>92 THEN RAISE EXCEPTION 'Business window must be at most 92 days' USING ERRCODE='22023'; END IF;
 IF jsonb_typeof(p_core)<>'object' OR p_core->>'entries' !~ '^[0-9]+$' OR p_core->>'creditMinor' !~ '^[0-9]+$' OR p_core->>'debitMinor' !~ '^[0-9]+$'
 THEN RAISE EXCEPTION 'Ledger control totals required' USING ERRCODE='22023'; END IF;
 BEGIN PERFORM data.require_staff(p_actor,p_person,ARRAY(SELECT role FROM analytics.purpose_roles WHERE purpose=p_purpose));
 EXCEPTION WHEN raise_exception THEN denial:='ROLE_NOT_PERMITTED_FOR_PURPOSE'; END;
 IF denial IS NULL AND EXISTS(SELECT 1 FROM jsonb_array_elements(t.inputs) x JOIN analytics.datasets d ON d.code=x->>'dataset' WHERE NOT p_purpose=ANY(d.purposes)) THEN
  denial:='PURPOSE_NOT_PERMITTED_FOR_DATASET';
 END IF;
 IF denial IS NOT NULL THEN
  INSERT INTO analytics.access_denials VALUES(target,p_purpose,p_transform,p_version,denial,p_actor,p_person);
  PERFORM analytics.audit(p_actor,p_person,'analytics.snapshot',target::text,'DENIED',denial);
  RETURN jsonb_build_object('outcome','DENIED','reason',denial,'denialId',target);
 END IF;
 PERFORM pg_advisory_xact_lock(hashtext('analytics.warehouse'));
 cut:=coalesce((SELECT max(seq) FROM analytics.facts),0);mcut:=clock_timestamp();
 -- Missing and stale sources for this window.
 FOR i IN SELECT * FROM jsonb_array_elements(t.inputs) LOOP
  IF NOT EXISTS(SELECT 1 FROM analytics.watermarks WHERE dataset=i->>'dataset' AND last_run IS NOT NULL) THEN
   flags:=flags||jsonb_build_object('code','MISSING_SOURCE','dataset',i->>'dataset');
  END IF;
 END LOOP;
 SELECT count(*) INTO missing FROM data.transaction_views v WHERE v.document->>'businessDate' BETWEEN p_from::text AND p_to::text
  AND NOT EXISTS(SELECT 1 FROM analytics.facts f WHERE f.dataset='ledger_entries' AND f.seq<=cut
   AND f.economic_key=v.operation_id||'|'||(v.document->>'postingKind')||'|'||v.account_id);
 IF missing>0 THEN flags:=flags||jsonb_build_object('code','STALE_SOURCE','dataset','ledger_entries','uningestedRows',missing); END IF;
 SELECT count(DISTINCT f.account_id) INTO missing FROM analytics.facts f WHERE f.dataset='ledger_entries' AND f.business_date BETWEEN p_from AND p_to AND f.seq<=cut
  AND f.record->>'accountKind'='CUSTOMER' AND NOT EXISTS(SELECT 1 FROM analytics.facts s WHERE s.dataset='account_states' AND s.account_id=f.account_id AND s.seq<=cut);
 IF missing>0 THEN flags:=flags||jsonb_build_object('code','MISSING_ACCOUNT_STATE','dataset','account_states','accounts',missing); END IF;
 SELECT count(*) INTO missing FROM analytics.ingestion_conflicts WHERE dataset='ledger_entries' AND business_date BETWEEN p_from AND p_to;
 IF missing>0 THEN flags:=flags||jsonb_build_object('code','ECONOMIC_CONFLICT','dataset','ledger_entries','conflicts',missing); END IF;
 -- Control totals: Core journal (authority) = warehouse input = report output + purpose exclusions.
 SELECT (p_core->>'entries')::bigint n,(p_core->>'creditMinor')::numeric credit,(p_core->>'debitMinor')::numeric debit INTO src;
 SELECT count(*) n,coalesce(sum(greatest(amount,0)),0) credit,coalesce(sum(greatest(-amount,0)),0) debit INTO inp FROM analytics.contributions(p_version,p_purpose,p_from,p_to,cut,mcut) c0;
 SELECT count(*) n,coalesce(sum(greatest(amount,0)),0) credit,coalesce(sum(greatest(-amount,0)),0) debit,count(DISTINCT party) parties INTO exc FROM analytics.contributions(p_version,p_purpose,p_from,p_to,cut,mcut) c0 WHERE NOT included;
 IF (src.n,src.credit,src.debit)<>(inp.n,inp.credit,inp.debit) THEN
  flags:=flags||jsonb_build_object('code','CONTROL_TOTAL_MISMATCH','missingEntries',src.n-inp.n,'missingCreditMinor',(src.credit-inp.credit)::text,'missingDebitMinor',(src.debit-inp.debit)::text);
 END IF;
 SELECT coalesce(jsonb_agg(jsonb_build_object('referenceId',c.reference_id,'conflictId',c.id,'caseId',c.case_id)),'[]'::jsonb) INTO e
  FROM data.reference_conflicts c WHERE c.state='REVIEW_REQUIRED' AND c.reference_id IN (SELECT party FROM analytics.contributions(p_version,p_purpose,p_from,p_to,cut,mcut) c0 WHERE party IS NOT NULL
   UNION SELECT h.reference_id FROM data.master_history h WHERE h.new_canonical IN (SELECT party FROM analytics.contributions(p_version,p_purpose,p_from,p_to,cut,mcut) c0));
 IF jsonb_array_length(e)>0 THEN flags:=flags||jsonb_build_object('code','UNRESOLVED_MASTER_CONFLICT','references',e,'handling','NO_AUTOMATIC_MERGE'); END IF;
 INSERT INTO analytics.snapshot_rows(snapshot_id,row_no,dimensions,entries,credit_minor,debit_minor)
 SELECT target,row_number() OVER (ORDER BY g.dimensions::text),g.dimensions,g.n,g.credit,g.debit
 FROM (SELECT dimensions,count(*) n,sum(greatest(amount,0)) credit,sum(greatest(-amount,0)) debit FROM analytics.contributions(p_version,p_purpose,p_from,p_to,cut,mcut) c0 WHERE included GROUP BY dimensions) g;
 SELECT coalesce(sum(entries),0) n,coalesce(sum(credit_minor),0) credit,coalesce(sum(debit_minor),0) debit INTO outp FROM analytics.snapshot_rows WHERE snapshot_id=target;
 digest:=analytics.result_digest(p_version,p_purpose,p_from,p_to,cut,mcut);
 control:=jsonb_build_object(
  'core',jsonb_build_object('source','CORE_JOURNAL','entries',src.n,'creditMinor',src.credit::text,'debitMinor',src.debit::text),
  'input',jsonb_build_object('entries',inp.n,'creditMinor',inp.credit::text,'debitMinor',inp.debit::text),
  'excluded',jsonb_build_object('entries',exc.n,'creditMinor',exc.credit::text,'debitMinor',exc.debit::text,'parties',exc.parties,'reason',
   CASE WHEN p.mandatory THEN 'NONE_MANDATORY_PURPOSE' ELSE 'ANALYTICS_RESTRICTION_OR_UNVERIFIED_PARTY' END),
  'output',jsonb_build_object('entries',outp.n,'creditMinor',outp.credit::text,'debitMinor',outp.debit::text),
  'reconciled',(src.n,src.credit,src.debit)=(inp.n,inp.credit,inp.debit) AND (inp.n,inp.credit,inp.debit)=(outp.n+exc.n,outp.credit+exc.credit,outp.debit+exc.debit));
 SELECT coalesce(jsonb_agg(jsonb_build_object('dataset',x.dataset,'schemaVersions',x.versions,'runs',x.runs,'facts',x.n) ORDER BY x.dataset),'[]'::jsonb) INTO inputs FROM (
  SELECT f.dataset,jsonb_agg(DISTINCT f.schema_version) versions,jsonb_agg(DISTINCT f.run_id) runs,count(*) n FROM analytics.facts f
  WHERE f.seq IN (SELECT seq FROM analytics.contributions(p_version,p_purpose,p_from,p_to,cut,mcut) c0) OR (f.dataset='account_states' AND f.seq<=cut AND f.account_id IN (SELECT ff.account_id FROM analytics.facts ff WHERE ff.seq IN (SELECT seq FROM analytics.contributions(p_version,p_purpose,p_from,p_to,cut,mcut) c0)))
  GROUP BY f.dataset) x;
 SELECT coalesce(jsonb_object_agg(d.code,jsonb_build_object('highWater',analytics.utc(w.high_water),'lastRun',w.last_run,'lastRunAt',analytics.utc(w.last_run_at),
   'lagSeconds',CASE WHEN w.checked_at IS NULL THEN NULL ELSE floor(extract(epoch FROM clock_timestamp()-w.checked_at)) END,'staleAfterSeconds',extract(epoch FROM d.stale_after)::bigint)),'{}'::jsonb)
  INTO marks FROM analytics.datasets d LEFT JOIN analytics.watermarks w ON w.dataset=d.code WHERE d.code IN (SELECT x->>'dataset' FROM jsonb_array_elements(t.inputs) x);
 SELECT * INTO prev FROM analytics.snapshots WHERE transform=p_transform AND purpose=p_purpose AND business_from=p_from AND business_to=p_to ORDER BY created_at DESC,id DESC LIMIT 1;
 IF FOUND THEN
  explanation:=jsonb_build_object('previousSnapshot',prev.id,'previousDigest',prev.result_digest,'digestChanged',prev.result_digest<>digest,
   'transformVersionChanged',prev.transform_version<>p_version,
   'entriesDelta',outp.n-(prev.control->'output'->>'entries')::bigint,
   'creditDeltaMinor',(outp.credit-(prev.control->'output'->>'creditMinor')::numeric)::text,'debitDeltaMinor',(outp.debit-(prev.control->'output'->>'debitMinor')::numeric)::text,
   'newFacts',(SELECT count(*) FROM analytics.contributions(p_version,p_purpose,p_from,p_to,cut,mcut) c WHERE c.seq>prev.fact_cut),
   'corrections',(SELECT coalesce(jsonb_agg(DISTINCT jsonb_build_object('batchId',f.record->>'batchId','originalBatchId',f.record->>'originalBatchId','postingKind',f.record->>'postingKind')),'[]'::jsonb)
     FROM analytics.facts f WHERE f.seq IN (SELECT seq FROM analytics.contributions(p_version,p_purpose,p_from,p_to,cut,mcut) c0 WHERE seq>prev.fact_cut) AND f.record ? 'originalBatchId'),
   'masterChanges',(SELECT count(*) FROM data.master_history h WHERE h.created_at>prev.master_cut AND h.created_at<=mcut));
 END IF;
 INSERT INTO analytics.snapshots VALUES(target,p_transform,p_version,t.digest,'LOCAL_WAREHOUSE',p_purpose,p_from,p_to,cut,mcut,inputs,marks,flags,
  CASE WHEN jsonb_array_length(flags)=0 THEN 'COMPLETE' ELSE 'INCOMPLETE' END,control,digest,prev.id,explanation,p_actor,p_person);
 PERFORM data.stage_event('analytics.snapshot-published',target,jsonb_build_object('snapshotId',target,'transform',p_transform,
  'transformVersion',p_version,'purpose',p_purpose,'businessFrom',p_from,'businessTo',p_to,'status',CASE WHEN jsonb_array_length(flags)=0 THEN 'COMPLETE' ELSE 'INCOMPLETE' END,
  'resultDigest',digest,'supersedes',prev.id));
 PERFORM analytics.audit(p_actor,p_person,'analytics.snapshot',target::text,'RECORDED',CASE WHEN jsonb_array_length(flags)=0 THEN 'COMPLETE' ELSE 'INCOMPLETE' END);
 RETURN analytics.snapshot_document(target,true)||jsonb_build_object('outcome','CREATED');
END $$;

CREATE OR REPLACE FUNCTION analytics.create_snapshot(p_actor jsonb,p_person uuid,p_transform text,p_version integer,p_purpose text,p_from date,p_to date) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,analytics AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the ledger''s control totals (P5)' USING ERRCODE='0A000'; END $$;
REVOKE ALL ON FUNCTION analytics.create_snapshot(jsonb,uuid,text,integer,text,date,date) FROM PUBLIC,bank_data;

-- ===================== audit =====================

CREATE OR REPLACE FUNCTION analytics.audit(p_actor jsonb,p_person uuid,p_action text,p_resource text,p_outcome text,p_reason text) RETURNS void
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog AS $$
DECLARE target uuid:=gen_random_uuid();BEGIN
 PERFORM data.stage_event('audit.recorded',target,jsonb_build_object('auditId',target,'stream','analytics','record',
  jsonb_build_object('actorIssuer',coalesce(p_actor->>'issuer','urn:piggybank:worker'),
  'actorSubject',coalesce(p_actor->>'subject','analytics-ingestion'),'actorPersonId',p_person,'representedParty',NULL,'action',p_action,'resource',p_resource,
  'outcome',p_outcome,'policyVersion','analytics-v1','reasonCode',p_reason,'correlationId',gen_random_uuid(),'occurredAt',analytics.utc(clock_timestamp()))));
END $$;

REVOKE ALL ON FUNCTION core.journal_totals(date,date),analytics.create_snapshot(jsonb,uuid,text,integer,text,date,date,jsonb) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION core.journal_totals(date,date) TO bank_core;
GRANT EXECUTE ON FUNCTION analytics.create_snapshot(jsonb,uuid,text,integer,text,date,date,jsonb) TO bank_data;

-- ===================== existing accounts =====================

INSERT INTO data.account_kinds(account_id,kind) SELECT id,kind FROM core.ledger_accounts ON CONFLICT DO NOTHING;
