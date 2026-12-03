-- P5 step 5B (ADR 0003): data and its warehouse check actors against the facts controls reports, not controls' tables.
--
-- The data service asks controls for the person behind an actor and that person's current unscoped role grants
-- (`GET /internal/v1/controls/roles`, or in process), and passes them for one statement as the transaction-local
-- setting `bank.actor_grants` = {"personId", "roles"} (bank_data's `ActorFacts`). data.actor_grants(person) reads it
-- and refuses a missing setting or another person. Trust, client and roles are still checked here. Like step 4B, a
-- revocation that commits during a call takes effect at the next call.
--
-- The person-to-party lookups for insights and notices still read controls and core (step 5C).

CREATE FUNCTION data.actor_grants(p_person uuid) RETURNS text[] LANGUAGE plpgsql STABLE SET search_path=pg_catalog AS $$
DECLARE g jsonb:=nullif(current_setting('bank.actor_grants',true),'')::jsonb;BEGIN
 IF g IS NULL OR p_person IS NULL OR g->>'personId' IS DISTINCT FROM p_person::text OR jsonb_typeof(g->'roles')<>'array' THEN
  RAISE EXCEPTION 'Current canonical identity required'; END IF;
 RETURN ARRAY(SELECT jsonb_array_elements_text(g->'roles'));
END $$;

CREATE OR REPLACE FUNCTION data.require_staff(p_actor jsonb,p_person uuid,p_roles text[]) RETURNS void
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog AS $$ BEGIN
 IF p_actor->>'trust' IS DISTINCT FROM 'WORKFORCE' THEN RAISE EXCEPTION 'Current trust context required'; END IF;
 IF NOT (data.actor_grants(p_person) && p_roles) THEN RAISE EXCEPTION 'Current operations role required'; END IF;
END $$;

CREATE FUNCTION data.require_customer(p_actor jsonb,p_person uuid) RETURNS void
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog AS $$ BEGIN
 IF p_actor->>'trust' IS DISTINCT FROM 'CUSTOMER' THEN RAISE EXCEPTION 'Current trust context required'; END IF;
 PERFORM data.actor_grants(p_person);
 IF coalesce(length(p_actor->>'clientId'),0) NOT BETWEEN 1 AND 256 THEN RAISE EXCEPTION 'Current client required'; END IF;
END $$;

CREATE OR REPLACE FUNCTION analytics.require(p_actor jsonb,p_person uuid,p_roles text[]) RETURNS void LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog AS $$
BEGIN PERFORM data.require_staff(p_actor,p_person,p_roles);
EXCEPTION WHEN raise_exception THEN RAISE EXCEPTION 'Analytics access denied: %',SQLERRM USING ERRCODE='42501'; END $$;

CREATE OR REPLACE FUNCTION analytics.create_snapshot(p_actor jsonb,p_person uuid,p_transform text,p_version integer,p_purpose text,p_from date,p_to date) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,analytics AS $$
DECLARE t analytics.transforms;p analytics.purposes;target uuid:=gen_random_uuid();denial text;cut bigint;mcut timestamptz;flags jsonb:='[]'::jsonb;
 inputs jsonb;marks jsonb;control jsonb;prev analytics.snapshots;explanation jsonb;digest text;i jsonb;missing integer;
 src record;inp record;exc record;outp record;e jsonb;BEGIN
 SELECT * INTO p FROM analytics.purposes WHERE code=p_purpose;IF NOT FOUND THEN RAISE EXCEPTION 'Unknown purpose' USING ERRCODE='22023'; END IF;
 SELECT * INTO t FROM analytics.transforms WHERE code=p_transform AND version=p_version;IF NOT FOUND THEN RAISE EXCEPTION 'Transform unavailable' USING ERRCODE='P0002'; END IF;
 IF p_from IS NULL OR p_to IS NULL OR p_from>p_to OR p_to-p_from>92 THEN RAISE EXCEPTION 'Business window must be at most 92 days' USING ERRCODE='22023'; END IF;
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
 SELECT count(*) n,coalesce(sum(greatest(e.delta,0)),0) credit,coalesce(sum(greatest(-e.delta,0)),0) debit INTO src
  FROM core.journal_entries e JOIN core.journal_batches b ON b.id=e.batch_id WHERE b.business_date BETWEEN p_from AND p_to;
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
 e:=jsonb_build_object('eventId',gen_random_uuid(),'eventType','analytics.snapshot-published','schemaVersion',1,'producer','data','aggregateId',target,'aggregateVersion',1,
  'occurredAt',analytics.utc(clock_timestamp()),'correlationId',target,'causationId',target::text,'data',jsonb_build_object('snapshotId',target,'transform',p_transform,
  'transformVersion',p_version,'purpose',p_purpose,'businessFrom',p_from,'businessTo',p_to,'status',CASE WHEN jsonb_array_length(flags)=0 THEN 'COMPLETE' ELSE 'INCOMPLETE' END,
  'resultDigest',digest,'supersedes',prev.id));
 INSERT INTO data.outbox(event_id,aggregate_id,aggregate_version,document,fingerprint) VALUES((e->>'eventId')::uuid,target,1,e,encode(sha256(convert_to(core.periodic_policy_canonical(e),'UTF8')),'hex'));
 PERFORM analytics.audit(p_actor,p_person,'analytics.snapshot',target::text,'RECORDED',CASE WHEN jsonb_array_length(flags)=0 THEN 'COMPLETE' ELSE 'INCOMPLETE' END);
 RETURN analytics.snapshot_document(target,true)||jsonb_build_object('outcome','CREATED');
END $$;

CREATE OR REPLACE FUNCTION analytics.require_purpose(p_actor jsonb,p_person uuid,p_purpose text,p_what text) RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,analytics AS $$
BEGIN
 PERFORM data.require_staff(p_actor,p_person,ARRAY(SELECT role FROM analytics.purpose_roles WHERE purpose=p_purpose));
 RETURN true;
EXCEPTION WHEN raise_exception THEN
 INSERT INTO analytics.access_denials VALUES(gen_random_uuid(),p_purpose,p_what,NULL,'ROLE_NOT_PERMITTED_FOR_PURPOSE',p_actor,p_person);
 PERFORM analytics.audit(p_actor,p_person,'analytics.'||split_part(p_what,':',1),p_what,'DENIED','ROLE_NOT_PERMITTED_FOR_PURPOSE');
 RETURN false;
END $$;

CREATE OR REPLACE FUNCTION analytics.view(p_actor jsonb,p_person uuid) RETURNS jsonb LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,analytics AS $$
BEGIN
 PERFORM analytics.require(p_actor,p_person,ARRAY(SELECT DISTINCT role FROM analytics.purpose_roles));
 RETURN jsonb_build_object(
  'adapters',(SELECT jsonb_agg(jsonb_build_object('code',code,'kind',kind,'status',status,'description',description) ORDER BY code) FROM analytics.adapters),
  'purposes',(SELECT jsonb_agg(jsonb_build_object('code',p.code,'mandatory',p.mandatory,'description',p.description,
    'permitted',EXISTS(SELECT 1 FROM analytics.purpose_roles r WHERE r.purpose=p.code AND r.role=ANY(data.actor_grants(p_person)))) ORDER BY p.code) FROM analytics.purposes p),
  'datasets',(SELECT jsonb_agg(jsonb_build_object('code',d.code,'source',d.source,'economicKey',d.economic_key,'purposes',d.purposes,'description',d.description,
    'staleAfterSeconds',extract(epoch FROM d.stale_after)::bigint,
    'schemas',(SELECT jsonb_agg(jsonb_build_object('version',s.version,'compatibility',s.compatibility,'fields',s.fields,'registeredAt',analytics.utc(s.registered_at)) ORDER BY s.version)
      FROM analytics.dataset_schemas s WHERE s.dataset=d.code),
    'sourceFields',(SELECT jsonb_agg(jsonb_build_object('name',f.name,'type',f.type) ORDER BY f.name) FROM analytics.source_fields f WHERE f.dataset=d.code),
    'facts',(SELECT count(*) FROM analytics.facts f WHERE f.dataset=d.code),
    'conflicts',(SELECT count(*) FROM analytics.ingestion_conflicts c WHERE c.dataset=d.code),
    'rejects',(SELECT count(*) FROM analytics.ingestion_rejects c WHERE c.dataset=d.code),
    'watermark',(SELECT jsonb_build_object('highWater',analytics.utc(w.high_water),'lastRun',w.last_run,'lastRunAt',analytics.utc(w.last_run_at),'checkedAt',analytics.utc(w.checked_at),
      'stale',w.checked_at<clock_timestamp()-d.stale_after) FROM analytics.watermarks w WHERE w.dataset=d.code)) ORDER BY d.code) FROM analytics.datasets d),
  'transforms',(SELECT jsonb_agg(jsonb_build_object('code',code,'version',version,'dimensions',dimensions,'definition',definition,'digest',digest) ORDER BY code,version) FROM analytics.transforms),
  'runs',(SELECT coalesce(jsonb_agg(x ORDER BY x->>'finishedAt' DESC),'[]'::jsonb) FROM (SELECT jsonb_build_object('id',id,'dataset',dataset,'schemaVersion',schema_version,'mode',mode,
    'read',read_count,'inserted',inserted,'duplicates',duplicates,'conflicts',conflicts,'rejected',rejected,'finishedAt',analytics.utc(finished_at)) x
    FROM analytics.ingestion_runs ORDER BY finished_at DESC LIMIT 20) r),
  'snapshots',(SELECT coalesce(jsonb_agg(x ORDER BY x->>'createdAt' DESC),'[]'::jsonb) FROM (SELECT analytics.snapshot_document(id,false) x FROM analytics.snapshots ORDER BY created_at DESC LIMIT 20) s),
  'denials',(SELECT coalesce(jsonb_agg(x ORDER BY x->>'deniedAt' DESC),'[]'::jsonb) FROM (SELECT jsonb_build_object('id',id,'purpose',purpose,'reason',reason,
    'requestedBy',requested_by->>'subject','deniedAt',analytics.utc(denied_at)) x FROM analytics.access_denials ORDER BY denied_at DESC LIMIT 10) d));
END $$;

CREATE OR REPLACE FUNCTION data.customer_messages(p_actor jsonb,p_person uuid) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$ BEGIN
 PERFORM data.require_customer(p_actor,p_person);
 RETURN jsonb_build_object(
  'purposes',(SELECT jsonb_agg(jsonb_build_object('code',p.code,'mandatory',p.mandatory,'description',p.description,'enabled',data.purpose_enabled(p_person,p.code)) ORDER BY p.code) FROM data.notification_purposes p),
  'messages',coalesce((SELECT jsonb_agg(jsonb_build_object('id',n.id,'purpose',n.purpose,'channel',n.channel,'recipient',n.recipient,'state',n.state,'createdAt',data.utc_text(n.created_at),
    'deliveredAt',data.utc_text(n.delivered_at),'subject',r.subject,'body',r.body,'template',n.template,'params',n.params) ORDER BY n.created_at DESC)
    FROM (SELECT * FROM data.notifications WHERE person_id=p_person AND state IN ('PENDING','DELIVERED','FAILED') ORDER BY created_at DESC LIMIT 50) n CROSS JOIN LATERAL data.render_notification(n.template,n.params) r),'[]'::jsonb));
END $$;

CREATE OR REPLACE FUNCTION data.set_notification_preference(p_actor jsonb,p_person uuid,p_purpose text,p_enabled boolean) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
DECLARE p data.notification_purposes;BEGIN
 PERFORM data.require_customer(p_actor,p_person);
 SELECT * INTO p FROM data.notification_purposes WHERE code=p_purpose;IF NOT FOUND THEN RAISE EXCEPTION 'Unknown purpose' USING ERRCODE='22023'; END IF;
 IF p.mandatory AND NOT p_enabled THEN RAISE EXCEPTION 'Mandatory notices cannot be disabled'; END IF;
 INSERT INTO data.notification_preferences VALUES(p_person,p_purpose,p_enabled,p_actor,clock_timestamp()) ON CONFLICT(person_id,purpose) DO UPDATE SET enabled=EXCLUDED.enabled,actor_context=EXCLUDED.actor_context,updated_at=EXCLUDED.updated_at;
 INSERT INTO data.notification_preference_history(person_id,purpose,enabled,actor_context) VALUES(p_person,p_purpose,p_enabled,p_actor);
 RETURN data.customer_messages(p_actor,p_person);
END $$;

CREATE OR REPLACE FUNCTION analytics.customer_insights(p_actor jsonb,p_person uuid) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,analytics AS $$
DECLARE permitted boolean;BEGIN
 PERFORM data.require_customer(p_actor,p_person);
 permitted:=coalesce(data.purpose_enabled(p_person,'MARKETING'),false);
 RETURN jsonb_build_object('marketingPermitted',permitted,
  'insights',(SELECT coalesce(jsonb_agg(jsonb_build_object('id',i.id,'source',i.source,'purpose',i.purpose,'title',i.title,'body',i.body,'actionRoute',i.action_route,
    'why',CASE WHEN i.source='PARTNER' THEN 'A partner you allowed marketing from suggested this ('||(i.provenance->>'partner')||').'
      WHEN i.purpose='MARKETING' THEN 'You allow product suggestions, and your recent account activity matched rule '||i.code||' v'||i.version||'.'
      ELSE 'Service notice: your account activity matched rule '||i.code||' v'||i.version||'.' END,
    'createdAt',analytics.utc(i.created_at)) ORDER BY i.created_at DESC),'[]'::jsonb)
   FROM analytics.insights i WHERE i.party_id IN (SELECT p.id FROM core.parties p JOIN controls.person_links l ON l.issuer=p.issuer AND l.subject=p.subject WHERE l.person_id=p_person)
    AND NOT EXISTS(SELECT 1 FROM analytics.insight_dismissals d WHERE d.insight_id=i.id)
    AND (i.purpose='SERVICE_OUTREACH' OR permitted)));
END $$;

CREATE OR REPLACE FUNCTION analytics.dismiss_insight(p_actor jsonb,p_person uuid,p_insight uuid) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,analytics AS $$
BEGIN
 PERFORM data.require_customer(p_actor,p_person);
 IF NOT EXISTS(SELECT 1 FROM analytics.insights i JOIN core.parties p ON p.id=i.party_id JOIN controls.person_links l ON l.issuer=p.issuer AND l.subject=p.subject
  WHERE i.id=p_insight AND l.person_id=p_person) THEN RAISE EXCEPTION 'Insight unavailable' USING ERRCODE='P0002'; END IF;
 INSERT INTO analytics.insight_dismissals VALUES(p_insight,p_actor) ON CONFLICT DO NOTHING;
 RETURN analytics.customer_insights(p_actor,p_person);
END $$;

REVOKE ALL ON FUNCTION data.actor_grants(uuid),data.require_customer(jsonb,uuid) FROM PUBLIC;
