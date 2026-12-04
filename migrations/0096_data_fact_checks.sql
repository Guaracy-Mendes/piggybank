-- P5 (ADR 0003): the facts checks of steps 5E-5G refuse a missing part instead of treating it as empty.
--
-- `jsonb_typeof(x)<>'array'` is NULL, not true, when x is absent, so a fact document without one of its parts passed
-- the check, and the part read as empty (no batches, no breaks, no entries, no control totals). The callers always
-- send complete facts; these redefinitions make the SQL refuse an incomplete one on its own (IS DISTINCT FROM). The
-- bodies are otherwise unchanged.

CREATE OR REPLACE FUNCTION data.require_quality_facts(p_facts jsonb) RETURNS void LANGUAGE plpgsql IMMUTABLE SET search_path=pg_catalog AS $$ BEGIN
 IF jsonb_typeof(p_facts->'ledger'->'batches') IS DISTINCT FROM 'array' OR jsonb_typeof(p_facts->'ledger'->'registeredAccounts') IS DISTINCT FROM 'array'
  OR jsonb_typeof(p_facts->'payments'->'submissions') IS DISTINCT FROM 'array' OR jsonb_typeof(p_facts->'payments'->'breaks') IS DISTINCT FROM 'array'
  OR jsonb_typeof(p_facts->'outbox') IS DISTINCT FROM 'object' THEN RAISE EXCEPTION 'Owner quality facts required' USING ERRCODE='22023'; END IF;
END $$;

CREATE OR REPLACE FUNCTION data.quality_view(p_actor jsonb,p_person uuid,p_facts jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
DECLARE newest_journal timestamptz;newest_projection timestamptz;oldest timestamptz;BEGIN
 PERFORM data.require_staff(p_actor,p_person,ARRAY['data_steward','case_reviewer','case_approver','operations_replay']);
 IF jsonb_typeof(p_facts->'ledger'->'batches') IS DISTINCT FROM 'array' THEN RAISE EXCEPTION 'Ledger quality facts required' USING ERRCODE='22023'; END IF;
 newest_journal:=(p_facts->'ledger'->>'newestJournalAt')::timestamptz;
 SELECT max(recorded_at) INTO newest_projection FROM data.transaction_views;
 SELECT min((b->>'postedAt')::timestamptz) INTO oldest FROM jsonb_array_elements(p_facts->'ledger'->'batches') b
  WHERE (b->>'postedAt')::timestamptz>clock_timestamp()-interval '7 days' AND NOT EXISTS(SELECT 1 FROM data.transaction_views t WHERE t.batch_id=(b->>'batchId')::uuid);
 RETURN jsonb_build_object('asOf',data.utc_text(clock_timestamp()),
  'freshness',jsonb_build_object('projection','data.transaction_views','newestJournalAt',data.utc_text(newest_journal),'newestProjectedAt',data.utc_text(newest_projection),
   'oldestUnprojectedAt',data.utc_text(oldest),'lagSeconds',CASE WHEN oldest IS NULL THEN 0 ELSE floor(extract(epoch FROM clock_timestamp()-oldest))::bigint END,'objectiveSeconds',(SELECT seconds FROM data.quality_thresholds WHERE check_code='STALE_PROJECTION'),
   'status',CASE WHEN oldest IS NULL THEN 'CURRENT' WHEN oldest>clock_timestamp()-data.threshold('STALE_PROJECTION') THEN 'WITHIN_OBJECTIVE' ELSE 'STALE' END),
  'alerts',coalesce((SELECT jsonb_agg(jsonb_build_object('id',q.id,'checkCode',q.check_code,'subject',q.subject,'state',q.state,'nextAction',q.next_action,'observation',q.observation,'caseId',q.case_id,
    'caseState',coalesce(c.state,'PENDING'),'firstDetectedAt',data.utc_text(q.first_detected_at),'lastDetectedAt',data.utc_text(q.last_detected_at),'clearedAt',data.utc_text(q.cleared_at),'acknowledgedAt',data.utc_text(q.acknowledged_at),'acknowledgement',q.acknowledgement)
    ORDER BY (q.state='OPEN') DESC,q.first_detected_at DESC) FROM (SELECT * FROM data.quality_alerts ORDER BY (state='OPEN') DESC,first_detected_at DESC LIMIT 100) q LEFT JOIN data.quality_case_states c ON c.case_id=q.case_id),'[]'::jsonb),
  'repairs',coalesce((SELECT jsonb_agg(jsonb_build_object('id',id,'batchId',batch_id,'rowsInserted',rows_inserted,'recordedAt',data.utc_text(recorded_at)) ORDER BY recorded_at DESC) FROM (SELECT * FROM data.projection_repairs ORDER BY recorded_at DESC LIMIT 20) r),'[]'::jsonb));
END $$;

CREATE OR REPLACE FUNCTION data.repair_projection(p_actor jsonb,p_person uuid,p_batch uuid,p_source jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
DECLARE origin uuid:=(p_source->>'originEvent')::uuid;n integer;target uuid:=gen_random_uuid();BEGIN
 PERFORM data.require_staff(p_actor,p_person,ARRAY['data_steward']);
 IF p_source->>'batchId' IS DISTINCT FROM p_batch::text OR jsonb_typeof(p_source->'entries') IS DISTINCT FROM 'array' THEN RAISE EXCEPTION 'Ledger repair source required' USING ERRCODE='22023'; END IF;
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

CREATE OR REPLACE FUNCTION analytics.create_snapshot(p_actor jsonb,p_person uuid,p_transform text,p_version integer,p_purpose text,p_from date,p_to date,p_core jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,analytics AS $$
DECLARE t analytics.transforms;p analytics.purposes;target uuid:=gen_random_uuid();denial text;cut bigint;mcut timestamptz;flags jsonb:='[]'::jsonb;
 inputs jsonb;marks jsonb;control jsonb;prev analytics.snapshots;explanation jsonb;digest text;i jsonb;missing integer;
 src record;inp record;exc record;outp record;e jsonb;BEGIN
 SELECT * INTO p FROM analytics.purposes WHERE code=p_purpose;IF NOT FOUND THEN RAISE EXCEPTION 'Unknown purpose' USING ERRCODE='22023'; END IF;
 SELECT * INTO t FROM analytics.transforms WHERE code=p_transform AND version=p_version;IF NOT FOUND THEN RAISE EXCEPTION 'Transform unavailable' USING ERRCODE='P0002'; END IF;
 IF p_from IS NULL OR p_to IS NULL OR p_from>p_to OR p_to-p_from>92 THEN RAISE EXCEPTION 'Business window must be at most 92 days' USING ERRCODE='22023'; END IF;
 IF jsonb_typeof(p_core) IS DISTINCT FROM 'object' OR coalesce(p_core->>'entries','') !~ '^[0-9]+$' OR coalesce(p_core->>'creditMinor','') !~ '^[0-9]+$' OR coalesce(p_core->>'debitMinor','') !~ '^[0-9]+$'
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
