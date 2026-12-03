-- owner: documents (and the ledger facts it now asks for). Microservices P5 step 4B (ADR 0003): statements, links,
-- legal holds and disposal stop reading other services' schemas.
--  * The ledger answers what statements need through its internal API: periodic status (with Core's business date),
--    the statement source (the native journal snapshot read under the same posting lock as before), the monthly
--    statement cycle and an account's registration. These core functions read only core.
--  * documents keeps its own projection of account owners and opening times (documents.statement_accounts), fed by
--    the ledger's account.changed events and backfilled here. Owners are set once at opening and never revoked, so a
--    lagging projection can only hide a brand-new account for a moment; it can never grant access.
--  * Staff calls carry the actor's current role grants, which the caller read from controls; customer calls carry the
--    person controls linked to the actor. Retention dates use documents' own clock seam (documents.records_clock()).
--  * Data-subject export and restriction effects still read and write other schemas (step 4C).
-- Expand-only: superseded signatures keep their names but refuse to run (0A000) and lose their grants.

-- ===================== core: facts for statements =====================

-- {"asOfDate": Core's business date, "accounts": {"<id>": [periodic activations with their finalization watermark]}}
CREATE FUNCTION core.periodic_status(p_accounts uuid[]) RETURNS jsonb LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 SELECT jsonb_build_object('asOfDate',to_char((core.periodic_clock() AT TIME ZONE 'UTC')::date,'YYYY-MM-DD'),
  'accounts',coalesce((SELECT jsonb_object_agg(a::text,coalesce((
     SELECT jsonb_agg(jsonb_build_object('activationId',pa.id,'policyId',pa.policy_id,'firstPeriodStart',to_char(pa.first_period_start,'YYYY-MM-DD'),
      'stoppedAt',to_char(s.stopped_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),
      'finalizedThrough',(SELECT to_char(max(f.period_end),'YYYY-MM-DD') FROM core.periodic_finalizations f WHERE f.activation_id=pa.id)) ORDER BY pa.id)
     FROM core.periodic_activations pa LEFT JOIN core.periodic_activation_stops s ON s.activation_id=pa.id WHERE pa.account_id=a),'[]'::jsonb))
   FROM unnest(p_accounts) a),'{}'::jsonb)) $$;

-- The exact native facts for one account-month, read after in-flight postings to the account committed (the same
-- FOR SHARE wait statements always used). Refuses rather than truncating or substituting a current balance.
CREATE FUNCTION core.statement_source(p_account uuid,p_start date) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE finish date;n integer;items jsonb;moved numeric;credits numeric;debits numeric;fees numeric;interest numeric;corrections numeric;opening numeric;closing numeric;linked jsonb;linked_count integer;
BEGIN
 IF p_start IS NULL OR p_start<>date_trunc('month',p_start)::date THEN RAISE EXCEPTION 'Calendar-month statement period required' USING ERRCODE='22023'; END IF;
 PERFORM 1 FROM core.account_registry WHERE id=p_account;
 IF NOT FOUND THEN RAISE EXCEPTION 'Account unavailable' USING ERRCODE='P0002'; END IF;
 PERFORM 1 FROM core.ledger_accounts WHERE id=p_account FOR SHARE;
 finish:=(p_start+interval '1 month')::date;
 SELECT count(*) INTO n FROM core.journal_entries e JOIN core.journal_batches j ON j.id=e.batch_id WHERE e.account_id=p_account AND j.business_date>=p_start AND j.business_date<finish;
 IF n>1000 THEN RAISE EXCEPTION 'Statement exceeds 1000 source facts; refusing truncation'; END IF;
 SELECT coalesce(jsonb_agg(jsonb_build_object('batchId',j.id,'businessDate',to_char(j.business_date,'YYYY-MM-DD'),'postedAt',to_char(j.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),'kind',j.posting_kind,'deltaMinor',e.delta::text,'originalBatchId',j.original_batch) ORDER BY j.business_date,j.created_at,j.id),'[]'::jsonb),
  coalesce(sum(e.delta::numeric),0),coalesce(sum(e.delta::numeric) FILTER(WHERE e.delta>0),0),coalesce(-sum(e.delta::numeric) FILTER(WHERE e.delta<0),0),
  coalesce(sum(e.delta::numeric) FILTER(WHERE j.posting_kind='PERIODIC_FEE'),0),coalesce(sum(e.delta::numeric) FILTER(WHERE j.posting_kind='PERIODIC_ACCRUAL'),0),
  coalesce(sum(e.delta::numeric) FILTER(WHERE j.original_batch IS NOT NULL),0)
 INTO items,moved,credits,debits,fees,interest,corrections
 FROM core.journal_entries e JOIN core.journal_batches j ON j.id=e.batch_id WHERE e.account_id=p_account AND j.business_date>=p_start AND j.business_date<finish;
 SELECT coalesce(sum(e.delta::numeric),0) INTO opening FROM core.journal_entries e JOIN core.journal_batches j ON j.id=e.batch_id WHERE e.account_id=p_account AND j.business_date<p_start;
 SELECT coalesce(sum(e.delta::numeric),0) INTO closing FROM core.journal_entries e JOIN core.journal_batches j ON j.id=e.batch_id WHERE e.account_id=p_account AND j.business_date<finish;
 IF closing IS DISTINCT FROM opening+moved THEN RAISE EXCEPTION 'Statement totals do not reconcile'; END IF;
 -- Linked corrections booked after the period are disclosed beside, never inside, the closed period totals.
 SELECT coalesce(jsonb_agg(jsonb_build_object('batchId',j.id,'businessDate',to_char(j.business_date,'YYYY-MM-DD'),'postedAt',to_char(j.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),'kind',j.posting_kind,'deltaMinor',e.delta::text,'originalBatchId',j.original_batch) ORDER BY j.business_date,j.created_at,j.id),'[]'::jsonb),count(*)
 INTO linked,linked_count FROM core.journal_entries e JOIN core.journal_batches j ON j.id=e.batch_id JOIN core.journal_batches o ON o.id=j.original_batch
 WHERE e.account_id=p_account AND j.business_date>=finish AND o.business_date>=p_start AND o.business_date<finish
   AND EXISTS(SELECT 1 FROM core.journal_entries oe WHERE oe.batch_id=o.id AND oe.account_id=p_account);
 IF linked_count>1000 THEN RAISE EXCEPTION 'Statement exceeds 1000 linked corrections; refusing truncation'; END IF;
 RETURN core.periodic_status(ARRAY[p_account])||jsonb_build_object('accountId',p_account,'periodStart',to_char(p_start,'YYYY-MM-DD'),
  'snapshot',jsonb_build_object('openingMinor',opening::text,'closingMinor',closing::text,'items',items,'linkedCorrections',linked,
   'totals',jsonb_build_object('creditsMinor',credits::text,'debitsMinor',debits::text,'netMinor',moved::text,'feesMinor',fees::text,'interestMinor',interest::text,'correctionsMinor',corrections::text,'itemCount',n,'linkedCorrectionCount',linked_count)));
END $$;

-- The statement cycle's month (the most recent closed month in Core's clock) and the accounts whose periodic
-- finalization for it is still pending; documents leaves those out until they are finalized.
CREATE FUNCTION core.statement_cycle() RETURNS jsonb LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 WITH m AS (SELECT (date_trunc('month',core.periodic_clock() AT TIME ZONE 'UTC')-interval '1 month')::date AS month)
 SELECT jsonb_build_object('asOfDate',to_char((core.periodic_clock() AT TIME ZONE 'UTC')::date,'YYYY-MM-DD'),'month',to_char(m.month,'YYYY-MM-DD'),
  'pending',coalesce((SELECT jsonb_agg(DISTINCT pa.account_id) FROM core.periodic_activations pa LEFT JOIN core.periodic_activation_stops s ON s.activation_id=pa.id
    WHERE s.id IS NULL AND pa.first_period_start<(m.month+interval '1 month')::date
      AND coalesce((SELECT max(period_end) FROM core.periodic_finalizations f WHERE f.activation_id=pa.id),'-infinity')<(m.month+interval '1 month')::date),'[]'::jsonb))
 FROM m $$;

-- Who owns an account and when it opened (owners are set at opening).
CREATE FUNCTION core.account_registration(p_account uuid) RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE r core.account_registry;BEGIN
 SELECT * INTO r FROM core.account_registry WHERE id=p_account;
 IF NOT FOUND THEN RAISE EXCEPTION 'Account unavailable' USING ERRCODE='P0002'; END IF;
 RETURN jsonb_build_object('accountId',r.id,'openedAt',to_char(r.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),
  'owners',coalesce((SELECT jsonb_agg(person_id ORDER BY person_id) FROM core.account_relationships WHERE account_id=r.id AND kind='OWNER' AND revoked_at IS NULL),'[]'::jsonb));
END $$;

REVOKE ALL ON FUNCTION core.periodic_status(uuid[]),core.statement_source(uuid,date),core.statement_cycle(),core.account_registration(uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION core.periodic_status(uuid[]),core.statement_source(uuid,date),core.statement_cycle(),core.account_registration(uuid) TO bank_core;

-- ===================== documents: own helpers =====================

-- Canonical JSON text, identical to the form record digests were always computed with.
CREATE FUNCTION documents.canonical(p_value jsonb) RETURNS text
LANGUAGE plpgsql IMMUTABLE STRICT SET search_path=pg_catalog,documents AS $$
DECLARE result text;
BEGIN
 CASE jsonb_typeof(p_value)
 WHEN 'object' THEN SELECT '{'||coalesce(string_agg(to_jsonb(k)::text||':'||documents.canonical(v),',' ORDER BY k COLLATE "C"),'')||'}' INTO result FROM jsonb_each(p_value) AS t(k,v);
 WHEN 'array' THEN SELECT '['||coalesce(string_agg(documents.canonical(v),',' ORDER BY n),'')||']' INTO result FROM jsonb_array_elements(p_value) WITH ORDINALITY AS t(v,n);
 ELSE result:=p_value::text;
 END CASE;
 RETURN result;
END $$;
REVOKE ALL ON FUNCTION documents.canonical(jsonb) FROM PUBLIC;
CREATE OR REPLACE FUNCTION documents.record_digest(p_value jsonb) RETURNS text LANGUAGE sql IMMUTABLE STRICT SECURITY DEFINER SET search_path=pg_catalog AS
$$ SELECT encode(sha256(convert_to(documents.canonical(p_value),'UTF8')),'hex') $$;

-- documents' clock for retention, disposal and export dates. A test seam like core.periodic_clock().
CREATE FUNCTION documents.records_clock() RETURNS timestamptz LANGUAGE sql VOLATILE SECURITY DEFINER SET search_path=pg_catalog AS $$ SELECT clock_timestamp() $$;
REVOKE ALL ON FUNCTION documents.records_clock() FROM PUBLIC;
CREATE OR REPLACE FUNCTION documents.records_today() RETURNS date LANGUAGE sql VOLATILE SECURITY DEFINER SET search_path=pg_catalog AS
$$ SELECT (documents.records_clock() AT TIME ZONE 'UTC')::date $$;

-- ===================== documents: projection of account owners =====================

CREATE TABLE documents.statement_accounts(
 account_id uuid PRIMARY KEY,owners uuid[] NOT NULL CHECK(cardinality(owners)>0),opened_at timestamptz NOT NULL,
 recorded_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX statement_accounts_owners ON documents.statement_accounts USING gin(owners);
REVOKE ALL ON documents.statement_accounts FROM bank_documents;
INSERT INTO documents.statement_accounts(account_id,owners,opened_at)
SELECT r.id,array_agg(x.person_id ORDER BY x.person_id),r.created_at FROM core.account_registry r JOIN core.account_relationships x ON x.account_id=r.id AND x.kind='OWNER' AND x.revoked_at IS NULL
GROUP BY r.id,r.created_at ON CONFLICT DO NOTHING;

-- p_registration: core.account_registration(id) as the ledger returned it. Idempotent.
CREATE FUNCTION documents.record_account(p_registration jsonb) RETURNS boolean LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE account uuid;owners uuid[];opened timestamptz;BEGIN
 IF jsonb_typeof(p_registration)<>'object' OR jsonb_typeof(p_registration->'owners')<>'array' OR jsonb_typeof(p_registration->'openedAt')<>'string' THEN
  RAISE EXCEPTION 'Invalid account registration' USING ERRCODE='22023'; END IF;
 account:=(p_registration->>'accountId')::uuid;opened:=(p_registration->>'openedAt')::timestamptz;
 SELECT coalesce(array_agg(o::uuid ORDER BY o::uuid),'{}') INTO owners FROM jsonb_array_elements_text(p_registration->'owners') o;
 IF account IS NULL OR cardinality(owners)=0 THEN RETURN false; END IF;
 INSERT INTO documents.statement_accounts(account_id,owners,opened_at) VALUES(account,owners,opened)
 ON CONFLICT(account_id) DO UPDATE SET owners=EXCLUDED.owners,opened_at=EXCLUDED.opened_at,recorded_at=clock_timestamp()
  WHERE documents.statement_accounts.owners IS DISTINCT FROM EXCLUDED.owners OR documents.statement_accounts.opened_at IS DISTINCT FROM EXCLUDED.opened_at;
 RETURN true;
END $$;
CREATE FUNCTION documents.person_accounts(p_person uuid) RETURNS uuid[] LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS
$$ SELECT coalesce(array_agg(account_id ORDER BY account_id),'{}') FROM documents.statement_accounts WHERE p_person=ANY(owners) $$;

CREATE OR REPLACE FUNCTION documents.account_owners(p_account uuid) RETURNS uuid[] LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS
$$ SELECT coalesce((SELECT owners FROM documents.statement_accounts WHERE account_id=p_account),'{}') $$;
CREATE OR REPLACE FUNCTION documents.is_owner(p_account uuid,p_person uuid) RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS
$$ SELECT EXISTS(SELECT 1 FROM documents.statement_accounts WHERE account_id=p_account AND p_person=ANY(owners)) $$;
CREATE OR REPLACE FUNCTION documents.person_hold_active(p_person uuid) RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS
$$ SELECT EXISTS(SELECT 1 FROM documents.legal_holds h WHERE NOT EXISTS(SELECT 1 FROM documents.legal_hold_releases r WHERE r.hold_id=h.id)
   AND (h.person_id=p_person OR h.account_id IN (SELECT account_id FROM documents.statement_accounts WHERE p_person=ANY(owners)))) $$;

-- ===================== documents: actors =====================

-- p_granted: the actor's current unscoped role grants, as controls returned them for this request.
CREATE FUNCTION documents.require_records_actor(p_actor jsonb,p_person uuid,p_roles text[],p_granted text[]) RETURNS void
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$ BEGIN
 IF p_actor->>'trust' IS DISTINCT FROM 'WORKFORCE' THEN RAISE EXCEPTION 'Current trust context required'; END IF;
 IF p_person IS NULL THEN RAISE EXCEPTION 'Current canonical identity required'; END IF;
 IF coalesce(length(p_actor->>'clientId'),0) NOT BETWEEN 1 AND 256 THEN RAISE EXCEPTION 'Current client required'; END IF;
 IF NOT coalesce(p_granted && p_roles,false) THEN RAISE EXCEPTION 'Current records role required'; END IF;
END $$;
-- p_person: the person controls linked to the customer's issuer and subject for this request.
CREATE FUNCTION documents.customer_actor(p_actor jsonb,p_person uuid) RETURNS void
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$ BEGIN
 IF p_actor->>'trust' IS DISTINCT FROM 'CUSTOMER' THEN RAISE EXCEPTION 'Current trust context required'; END IF;
 IF p_person IS NULL THEN RAISE EXCEPTION 'Current canonical identity required'; END IF;
 IF coalesce(length(p_actor->>'clientId'),0) NOT BETWEEN 1 AND 256 THEN RAISE EXCEPTION 'Current client required'; END IF;
END $$;
CREATE FUNCTION documents.statement_actor(p_actor jsonb,p_person uuid,p_staff boolean,p_granted text[]) RETURNS void
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$ BEGIN
 IF p_staff THEN PERFORM documents.require_records_actor(p_actor,p_person,ARRAY['account_support','records_officer'],p_granted);
 ELSE PERFORM documents.customer_actor(p_actor,p_person); END IF;
END $$;

-- ===================== documents: statements =====================

-- p_facts: {"asOfDate": Core's business date, "accounts": {"<id>": periodic activations}} (core.periodic_status).
-- Ready when the UTC month has ended in Core's clock and every enrolled periodic policy is finalized through it.
CREATE FUNCTION documents.statement_readiness(p_account uuid,p_start date,p_facts jsonb) RETURNS jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE finish date;today date;reasons text[]:='{}';periodic jsonb:='[]';a jsonb;watermark date;opened date;stopped timestamptz;
BEGIN
 IF p_start IS NULL OR p_start<>date_trunc('month',p_start)::date THEN RAISE EXCEPTION 'Calendar-month statement period required' USING ERRCODE='22023'; END IF;
 IF jsonb_typeof(p_facts)<>'object' OR jsonb_typeof(p_facts->'asOfDate')<>'string' OR jsonb_typeof(coalesce(p_facts->'accounts'->(p_account::text),'[]'))<>'array' THEN
  RAISE EXCEPTION 'Invalid periodic status' USING ERRCODE='22023'; END IF;
 today:=(p_facts->>'asOfDate')::date;
 finish:=(p_start+interval '1 month')::date;
 SELECT (opened_at AT TIME ZONE 'UTC')::date INTO opened FROM documents.statement_accounts WHERE account_id=p_account;
 IF NOT FOUND THEN RAISE EXCEPTION 'Account unavailable' USING ERRCODE='P0002'; END IF;
 IF opened>=finish THEN reasons:=array_append(reasons,'ACCOUNT_NOT_OPEN_IN_PERIOD'); END IF;
 IF finish>today THEN reasons:=array_append(reasons,'PERIOD_OPEN'); END IF;
 FOR a IN SELECT x FROM jsonb_array_elements(coalesce(p_facts->'accounts'->(p_account::text),'[]')) x
  WHERE (x->>'firstPeriodStart')::date<finish ORDER BY (x->>'activationId')::uuid LOOP
  watermark:=(a->>'finalizedThrough')::date;stopped:=(a->>'stoppedAt')::timestamptz;
  periodic:=periodic||jsonb_build_object('activationId',(a->>'activationId')::uuid,'policyId',(a->>'policyId')::uuid,'finalizedThrough',watermark,'stoppedAt',documents.utc_text(stopped));
  IF (stopped IS NULL OR stopped>=(finish::timestamp AT TIME ZONE 'UTC')) AND (watermark IS NULL OR watermark<finish) AND NOT ('PERIODIC_FINALIZATION_PENDING'=ANY(reasons)) THEN
   reasons:=array_append(reasons,'PERIODIC_FINALIZATION_PENDING');
  END IF;
 END LOOP;
 RETURN jsonb_build_object('periodStart',p_start,'periodEnd',finish,'asOfDate',today,'ready',cardinality(reasons)=0,'reasons',to_jsonb(reasons),'periodic',periodic);
END $$;

-- p_source: core.statement_source(account, start) as the ledger returned it.
CREATE FUNCTION documents.generate_statement_internal(p_actor jsonb,p_person uuid,p_account uuid,p_start date,p_source jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE ready jsonb;finish date;snap jsonb;basis jsonb;sdigest text;prior documents.statement_versions;prior_doc jsonb;reason text;policy documents.retention_policies;
 owners uuid[];doc jsonb;cdigest text;target uuid:=gen_random_uuid();stamp timestamptz;next_version integer;
BEGIN
 IF jsonb_typeof(p_source)<>'object' OR (p_source->>'accountId')::uuid IS DISTINCT FROM p_account OR (p_source->>'periodStart')::date IS DISTINCT FROM p_start
  OR jsonb_typeof(p_source->'snapshot')<>'object' OR jsonb_typeof(p_source->'snapshot'->'items')<>'array' OR jsonb_typeof(p_source->'snapshot'->'linkedCorrections')<>'array' THEN
  RAISE EXCEPTION 'Invalid statement source' USING ERRCODE='22023'; END IF;
 PERFORM pg_advisory_xact_lock(hashtextextended('documents.statement:'||p_account||':'||p_start,0));
 ready:=documents.statement_readiness(p_account,p_start,p_source);
 IF NOT (ready->>'ready')::boolean THEN
  PERFORM documents.audit(p_actor,p_person,'GENERATE','NOT_READY',(SELECT string_agg(x,',') FROM jsonb_array_elements_text(ready->'reasons') x),NULL,p_account);
  RETURN jsonb_build_object('state','NOT_READY','accountId',p_account,'readiness',ready);
 END IF;
 finish:=(p_start+interval '1 month')::date;
 snap:=p_source->'snapshot';
 basis:=jsonb_build_object('accountId',p_account,'periodStart',p_start,'periodEnd',finish,'currency','TST','openingMinor',snap->'openingMinor','closingMinor',snap->'closingMinor','items',snap->'items','linkedCorrections',snap->'linkedCorrections');
 sdigest:=documents.record_digest(basis);
 SELECT * INTO prior FROM documents.statement_versions WHERE account_id=p_account AND period_start=p_start ORDER BY version DESC LIMIT 1;
 IF FOUND THEN
  IF EXISTS(SELECT 1 FROM documents.statement_disposals WHERE version_id=prior.id) THEN RAISE EXCEPTION 'Statement period was disposed under retention policy'; END IF;
  IF prior.snapshot_digest=sdigest THEN
   PERFORM documents.audit(p_actor,p_person,'GENERATE','REPLAYED','SAME_SNAPSHOT',prior.id,p_account);
   RETURN jsonb_build_object('state','READY','created',false,'id',prior.id,'accountId',p_account,'periodStart',p_start,'version',prior.version,'reason',prior.reason,'contentDigest',prior.content_digest);
  END IF;
  SELECT document INTO STRICT prior_doc FROM documents.statement_objects WHERE version_id=prior.id;
  reason:=CASE WHEN prior_doc->'items'=snap->'items' AND prior_doc->'openingMinor'=snap->'openingMinor' THEN 'LINKED_CORRECTION' ELSE 'SOURCE_CHANGED' END;
  next_version:=prior.version+1;
 ELSE reason:='INITIAL';next_version:=1;
 END IF;
 SELECT * INTO STRICT policy FROM documents.retention_policies WHERE record_class='STATEMENT' AND effective_from<=documents.records_today() ORDER BY version DESC LIMIT 1;
 owners:=documents.account_owners(p_account);
 IF cardinality(owners)=0 THEN RAISE EXCEPTION 'Current account owner required'; END IF;
 stamp:=clock_timestamp();
 doc:=jsonb_build_object('formatVersion',1,'source','DOCUMENTS_STATEMENT_V1','label','SYNTHETIC_TST_NOT_A_TAX_FORM','id',target,'accountId',p_account,
  'periodStart',p_start,'periodEnd',finish,'version',next_version,'supersedes',prior.id,'reason',reason,'currency','TST','scale',2,
  'openingMinor',snap->'openingMinor','closingMinor',snap->'closingMinor','totals',snap->'totals','items',snap->'items','linkedCorrections',snap->'linkedCorrections',
  'snapshotDigest',sdigest,'readiness',ready,
  'retention',jsonb_build_object('policyId',policy.id,'policyVersion',policy.version,'retainUntil',finish+policy.retain_days),'generatedAt',documents.utc_text(stamp));
 cdigest:=documents.record_digest(doc);
 INSERT INTO documents.statement_versions VALUES(target,p_account,owners,p_start,finish,next_version,prior.id,reason,sdigest,cdigest,octet_length(doc::text),policy.id,finish+policy.retain_days,p_actor,stamp);
 INSERT INTO documents.statement_objects VALUES(target,doc,cdigest);
 PERFORM documents.audit(p_actor,p_person,'GENERATE','CREATED',reason,target,p_account);
 RETURN jsonb_build_object('state','READY','created',true,'id',target,'accountId',p_account,'periodStart',p_start,'version',next_version,'supersedes',prior.id,'reason',reason,'contentDigest',cdigest);
END $$;
CREATE FUNCTION documents.generate_statement(p_actor jsonb,p_person uuid,p_account uuid,p_start date,p_staff boolean,p_granted text[],p_source jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$ BEGIN
 PERFORM documents.statement_actor(p_actor,p_person,p_staff,p_granted);
 IF NOT p_staff AND NOT documents.is_owner(p_account,p_person) THEN RAISE EXCEPTION 'Account unavailable' USING ERRCODE='P0002'; END IF;
 RETURN documents.generate_statement_internal(p_actor,p_person,p_account,p_start,p_source);
END $$;

-- Statement cycle. p_cycle: core.statement_cycle() ({"month", "pending": accounts still awaiting periodic
-- finalization}). Accounts open before the month ended, with an owner and no version for the month, least recently
-- attempted first so accounts that keep failing cannot starve the others.
CREATE FUNCTION documents.due_statement_accounts(p_cycle jsonb,p_limit integer) RETURNS jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE month date;pending uuid[];BEGIN
 IF p_limit NOT BETWEEN 1 AND 500 THEN RAISE EXCEPTION 'Bounded statement cycle required'; END IF;
 IF jsonb_typeof(p_cycle)<>'object' OR jsonb_typeof(p_cycle->'pending')<>'array' THEN RAISE EXCEPTION 'Invalid statement cycle' USING ERRCODE='22023'; END IF;
 month:=(p_cycle->>'month')::date;
 IF month IS NULL OR month<>date_trunc('month',month)::date THEN RAISE EXCEPTION 'Invalid statement cycle' USING ERRCODE='22023'; END IF;
 SELECT coalesce(array_agg(x::uuid),'{}') INTO pending FROM jsonb_array_elements_text(p_cycle->'pending') x;
 RETURN jsonb_build_object('month',month,'accounts',coalesce((SELECT jsonb_agg(c.account_id ORDER BY c.attempted NULLS FIRST,c.account_id) FROM (
  SELECT a.account_id,(SELECT max(d.occurred_at) FROM documents.document_access d WHERE d.account_id=a.account_id AND d.action='GENERATE' AND d.subject='statement-cycle') AS attempted
  FROM documents.statement_accounts a WHERE (a.opened_at AT TIME ZONE 'UTC')::date<(month+interval '1 month')::date AND NOT a.account_id=ANY(pending)
   AND NOT EXISTS(SELECT 1 FROM documents.statement_versions v WHERE v.account_id=a.account_id AND v.period_start=month)
  ORDER BY attempted NULLS FIRST,a.account_id LIMIT p_limit) c),'[]'::jsonb));
END $$;
-- One account of the cycle. p_source: the ledger's statement source, or NULL with p_error when it was refused.
CREATE FUNCTION documents.generate_due_statement(p_account uuid,p_month date,p_source jsonb,p_error text) RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE result jsonb;actor jsonb:=jsonb_build_object('issuer','urn:piggybank:worker','subject','statement-cycle','trust','SERVICE','clientId','bank-worker');
BEGIN
 IF p_source IS NULL THEN
  PERFORM documents.audit(actor,NULL,'GENERATE','NOT_READY',left(coalesce(p_error,'Statement source unavailable'),200),NULL,p_account);
  RETURN false;
 END IF;
 BEGIN
  result:=documents.generate_statement_internal(actor,NULL,p_account,p_month,p_source);
  RETURN coalesce((result->>'created')::boolean,false);
 EXCEPTION WHEN OTHERS THEN
  PERFORM documents.audit(actor,NULL,'GENERATE','NOT_READY',left(SQLERRM,200),NULL,p_account);
  RETURN false;
 END;
END $$;

CREATE FUNCTION documents.statement_link(p_actor jsonb,p_person uuid,p_version uuid,p_staff boolean,p_granted text[]) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE v documents.statement_versions;token text;link uuid:=gen_random_uuid();stamp timestamptz:=clock_timestamp();
BEGIN
 PERFORM documents.statement_actor(p_actor,p_person,p_staff,p_granted);
 SELECT * INTO v FROM documents.statement_versions WHERE id=p_version;
 IF NOT FOUND OR (NOT p_staff AND NOT documents.is_owner(v.account_id,p_person)) THEN
  PERFORM documents.audit(p_actor,p_person,'LINK','DENIED','NOT_AUTHORIZED',p_version);
  RETURN jsonb_build_object('outcome','DENIED','reason','NOT_AUTHORIZED');
 END IF;
 IF EXISTS(SELECT 1 FROM documents.statement_disposals WHERE version_id=v.id) THEN
  PERFORM documents.audit(p_actor,p_person,'LINK','DENIED','DISPOSED',v.id,v.account_id);
  RETURN jsonb_build_object('outcome','DENIED','reason','DISPOSED');
 END IF;
 token:=replace(gen_random_uuid()::text,'-','')||replace(gen_random_uuid()::text,'-','');
 INSERT INTO documents.statement_links VALUES(link,v.id,encode(sha256(convert_to(token,'UTF8')),'hex'),p_actor->>'issuer',p_actor->>'subject',p_actor->>'clientId',p_actor->>'trust',p_person,stamp,stamp+interval '2 minutes',NULL);
 PERFORM documents.audit(p_actor,p_person,'LINK','CREATED','SINGLE_USE_TWO_MINUTES',v.id,v.account_id,link);
 RETURN jsonb_build_object('outcome','GRANTED','linkId',link,'token',token,'expiresAt',documents.utc_text(stamp+interval '2 minutes'));
END $$;
CREATE FUNCTION documents.redeem_statement_link(p_actor jsonb,p_person uuid,p_token text,p_staff boolean,p_granted text[]) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE l documents.statement_links;v documents.statement_versions;o documents.statement_objects;denied text;successor uuid;
BEGIN
 PERFORM documents.statement_actor(p_actor,p_person,p_staff,p_granted);
 IF p_token IS NULL OR p_token!~'^[0-9a-f]{64}$' THEN denied:='UNKNOWN_REFERENCE';
 ELSE
  SELECT * INTO l FROM documents.statement_links WHERE token_digest=encode(sha256(convert_to(p_token,'UTF8')),'hex') FOR UPDATE;
  IF NOT FOUND THEN denied:='UNKNOWN_REFERENCE';
  ELSIF l.issuer<>p_actor->>'issuer' OR l.subject<>p_actor->>'subject' OR l.trust<>p_actor->>'trust' OR l.person_id<>p_person THEN denied:='ACTOR_MISMATCH';
  ELSIF l.used_at IS NOT NULL THEN denied:='ALREADY_USED';
  ELSIF l.expires_at<=clock_timestamp() THEN denied:='EXPIRED';
  ELSE
   SELECT * INTO STRICT v FROM documents.statement_versions WHERE id=l.version_id;
   IF NOT p_staff AND NOT documents.is_owner(v.account_id,p_person) THEN denied:='NOT_AUTHORIZED';
   ELSE
    SELECT * INTO o FROM documents.statement_objects WHERE version_id=v.id;
    IF NOT FOUND THEN denied:='DISPOSED';
    ELSIF o.digest<>v.content_digest OR documents.record_digest(o.document)<>v.content_digest THEN denied:='INTEGRITY_CONFLICT';
    END IF;
   END IF;
  END IF;
 END IF;
 IF denied IS NOT NULL THEN
  PERFORM documents.audit(p_actor,p_person,'RETRIEVE','DENIED',denied,l.version_id,v.account_id,l.id);
  RETURN jsonb_build_object('outcome','DENIED','reason',denied);
 END IF;
 UPDATE documents.statement_links SET used_at=clock_timestamp() WHERE id=l.id;
 SELECT id INTO successor FROM documents.statement_versions WHERE supersedes=v.id;
 PERFORM documents.audit(p_actor,p_person,'RETRIEVE','GRANTED','SINGLE_USE_CONSUMED',v.id,v.account_id,l.id);
 RETURN jsonb_build_object('outcome','GRANTED','document',o.document,'contentDigest',o.digest,'supersededBy',successor);
END $$;

CREATE FUNCTION documents.account_statement_periods(p_account uuid,p_staff boolean,p_facts jsonb) RETURNS jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE opened date;newest date;m date;result jsonb:='[]';
BEGIN
 newest:=date_trunc('month',(p_facts->>'asOfDate')::date)::date;
 SELECT date_trunc('month',opened_at AT TIME ZONE 'UTC')::date INTO STRICT opened FROM documents.statement_accounts WHERE account_id=p_account;
 m:=newest;
 WHILE m>=opened AND m>newest-interval '24 months' LOOP
  result:=result||jsonb_build_object('periodStart',m,'periodEnd',(m+interval '1 month')::date,'readiness',documents.statement_readiness(p_account,m,p_facts),
   'versions',coalesce((SELECT jsonb_agg(documents.statement_version_json(v,p_staff) ORDER BY v.version DESC) FROM documents.statement_versions v WHERE v.account_id=p_account AND v.period_start=m),'[]'::jsonb));
  m:=(m-interval '1 month')::date;
 END LOOP;
 RETURN result;
END $$;
-- p_facts: core.periodic_status(documents.person_accounts(p_person)).
CREATE FUNCTION documents.customer_documents(p_actor jsonb,p_person uuid,p_facts jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$ BEGIN
 PERFORM documents.customer_actor(p_actor,p_person);
 IF jsonb_typeof(p_facts)<>'object' OR jsonb_typeof(p_facts->'asOfDate')<>'string' THEN RAISE EXCEPTION 'Invalid periodic status' USING ERRCODE='22023'; END IF;
 RETURN jsonb_build_object('asOfDate',(p_facts->>'asOfDate')::date,
  'accounts',coalesce((SELECT jsonb_agg(jsonb_build_object('accountId',a.account_id,'periods',documents.account_statement_periods(a.account_id,false,p_facts)) ORDER BY a.account_id)
    FROM documents.statement_accounts a WHERE p_person=ANY(a.owners)),'[]'::jsonb),
  'dataRequests',coalesce((SELECT jsonb_agg(documents.data_request_json(d,false) ORDER BY d.submitted_at DESC) FROM documents.data_requests d WHERE d.person_id=p_person),'[]'::jsonb),
  'policies',(SELECT jsonb_agg(document ORDER BY record_class,version) FROM documents.retention_policies));
END $$;
-- p_facts: core.periodic_status(ARRAY[p_account]).
CREATE FUNCTION documents.staff_documents(p_actor jsonb,p_person uuid,p_account uuid,p_granted text[],p_facts jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE owners uuid[];BEGIN
 PERFORM documents.require_records_actor(p_actor,p_person,ARRAY['account_support','records_officer','records_approver'],p_granted);
 PERFORM 1 FROM documents.statement_accounts WHERE account_id=p_account;IF NOT FOUND THEN RAISE EXCEPTION 'Account unavailable' USING ERRCODE='P0002'; END IF;
 IF jsonb_typeof(p_facts)<>'object' OR jsonb_typeof(p_facts->'asOfDate')<>'string' THEN RAISE EXCEPTION 'Invalid periodic status' USING ERRCODE='22023'; END IF;
 owners:=documents.account_owners(p_account);
 RETURN jsonb_build_object('accountId',p_account,'owners',to_jsonb(owners),'asOfDate',(p_facts->>'asOfDate')::date,'periods',documents.account_statement_periods(p_account,true,p_facts),
  'legalHolds',coalesce((SELECT jsonb_agg(jsonb_build_object('id',h.id,'scope',h.scope,'accountId',h.account_id,'personId',h.person_id,'reason',h.reason,'reference',h.reference,'placedBy',h.placed_by,'placedAt',documents.utc_text(h.placed_at),
    'active',r.hold_id IS NULL,'releasedBy',r.released_by,'releasedAt',documents.utc_text(r.released_at),'releaseReason',r.reason) ORDER BY h.placed_at DESC)
    FROM documents.legal_holds h LEFT JOIN documents.legal_hold_releases r ON r.hold_id=h.id WHERE h.account_id=p_account OR h.person_id=ANY(owners)),'[]'::jsonb),
  'access',coalesce((SELECT jsonb_agg(jsonb_build_object('id',a.id,'versionId',a.version_id,'linkId',a.link_id,'trust',a.trust,'personId',a.person_id,'action',a.action,'outcome',a.outcome,'reason',a.reason,'occurredAt',documents.utc_text(a.occurred_at)) ORDER BY a.occurred_at DESC)
    FROM (SELECT * FROM documents.document_access WHERE account_id=p_account OR version_id IN (SELECT id FROM documents.statement_versions WHERE account_id=p_account) ORDER BY occurred_at DESC LIMIT 50) a),'[]'::jsonb),
  'dataRequests',coalesce((SELECT jsonb_agg(documents.data_request_json(d,true) ORDER BY d.submitted_at DESC) FROM documents.data_requests d WHERE d.person_id=ANY(owners)),'[]'::jsonb),
  'policies',(SELECT jsonb_agg(document ORDER BY record_class,version) FROM documents.retention_policies));
END $$;
CREATE FUNCTION documents.staff_data_requests(p_actor jsonb,p_person uuid,p_granted text[]) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$ BEGIN
 PERFORM documents.require_records_actor(p_actor,p_person,ARRAY['records_officer','records_approver'],p_granted);
 RETURN coalesce((SELECT jsonb_agg(documents.data_request_json(d,true) ORDER BY d.submitted_at DESC) FROM (SELECT * FROM documents.data_requests ORDER BY submitted_at DESC LIMIT 100) d),'[]'::jsonb);
END $$;

-- ===================== documents: legal holds and disposal =====================

-- p_person_known: whether controls knows the held person (PERSON scope), as it answered for this request.
CREATE FUNCTION documents.place_legal_hold(p_actor jsonb,p_person uuid,p_key uuid,p_data jsonb,p_granted text[],p_person_known boolean) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE h documents.legal_holds;target uuid:=gen_random_uuid();account uuid;person uuid;
BEGIN
 PERFORM documents.require_records_actor(p_actor,p_person,ARRAY['records_officer'],p_granted);
 IF p_key IS NULL OR jsonb_typeof(p_data)<>'object' OR EXISTS(SELECT 1 FROM jsonb_object_keys(p_data) k WHERE k NOT IN ('scope','accountId','personId','reason','reference')) THEN RAISE EXCEPTION 'Invalid legal hold request' USING ERRCODE='22023'; END IF;
 PERFORM pg_advisory_xact_lock(hashtextextended('documents.legal-holds',0));
 SELECT * INTO h FROM documents.legal_holds WHERE issuer=p_actor->>'issuer' AND subject=p_actor->>'subject' AND client_id=p_actor->>'clientId' AND request_key=p_key;
 IF FOUND THEN
  IF h.scope IS DISTINCT FROM p_data->>'scope' OR h.account_id IS DISTINCT FROM (p_data->>'accountId')::uuid OR h.person_id IS DISTINCT FROM (p_data->>'personId')::uuid OR h.reason IS DISTINCT FROM trim(p_data->>'reason') OR h.reference IS DISTINCT FROM trim(p_data->>'reference') THEN RAISE EXCEPTION 'Legal hold request key conflict'; END IF;
  RETURN jsonb_build_object('id',h.id,'created',false);
 END IF;
 IF p_data->>'scope'='ACCOUNT' THEN account:=(p_data->>'accountId')::uuid;
  IF p_data ? 'personId' OR NOT EXISTS(SELECT 1 FROM documents.statement_accounts WHERE account_id=account) THEN RAISE EXCEPTION 'Existing account required for account hold' USING ERRCODE='P0002'; END IF;
 ELSIF p_data->>'scope'='PERSON' THEN person:=(p_data->>'personId')::uuid;
  IF p_data ? 'accountId' OR NOT coalesce(p_person_known,false) THEN RAISE EXCEPTION 'Existing person required for person hold' USING ERRCODE='P0002'; END IF;
 ELSE RAISE EXCEPTION 'Supported legal hold scope required' USING ERRCODE='22023';
 END IF;
 INSERT INTO documents.legal_holds VALUES(target,p_actor->>'issuer',p_actor->>'subject',p_actor->>'clientId',p_key,p_data->>'scope',account,person,trim(p_data->>'reason'),trim(p_data->>'reference'),p_person,p_actor,clock_timestamp());
 PERFORM documents.audit(p_actor,p_person,'LEGAL_HOLD','CREATED',p_data->>'scope',NULL,account);
 RETURN jsonb_build_object('id',target,'created',true);
END $$;
CREATE FUNCTION documents.release_legal_hold(p_actor jsonb,p_person uuid,p_hold uuid,p_reason text,p_granted text[]) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE h documents.legal_holds;r documents.legal_hold_releases;
BEGIN
 PERFORM documents.require_records_actor(p_actor,p_person,ARRAY['records_approver'],p_granted);
 PERFORM pg_advisory_xact_lock(hashtextextended('documents.legal-holds',0));
 SELECT * INTO h FROM documents.legal_holds WHERE id=p_hold;
 IF NOT FOUND THEN RAISE EXCEPTION 'Legal hold unavailable' USING ERRCODE='P0002'; END IF;
 IF h.placed_by=p_person THEN RAISE EXCEPTION 'Independent legal hold release required'; END IF;
 SELECT * INTO r FROM documents.legal_hold_releases WHERE hold_id=p_hold;
 IF FOUND THEN
  IF r.released_by<>p_person OR r.reason<>trim(p_reason) THEN RAISE EXCEPTION 'Legal hold already released'; END IF;
  RETURN jsonb_build_object('id',p_hold,'released',false);
 END IF;
 INSERT INTO documents.legal_hold_releases VALUES(p_hold,p_person,p_actor,trim(p_reason),clock_timestamp());
 PERFORM documents.audit(p_actor,p_person,'HOLD_RELEASE','COMPLETED',h.scope,NULL,h.account_id);
 RETURN jsonb_build_object('id',p_hold,'released',true);
END $$;
CREATE FUNCTION documents.dispose_statement(p_actor jsonb,p_person uuid,p_version uuid,p_reason text,p_granted text[]) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$ BEGIN
 PERFORM documents.require_records_actor(p_actor,p_person,ARRAY['records_officer'],p_granted);
 IF length(trim(coalesce(p_reason,''))) NOT BETWEEN 3 AND 500 THEN RAISE EXCEPTION 'Disposal reason required' USING ERRCODE='22023'; END IF;
 RETURN documents.dispose_statement_internal(p_actor,p_person,p_version,p_reason,NULL);
END $$;
CREATE FUNCTION documents.dispose_data_export(p_actor jsonb,p_person uuid,p_request uuid,p_reason text,p_granted text[]) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE x documents.data_exports;today date:=documents.records_today();evidence jsonb;stamp timestamptz:=clock_timestamp();
BEGIN
 PERFORM documents.require_records_actor(p_actor,p_person,ARRAY['records_officer'],p_granted);
 IF length(trim(coalesce(p_reason,''))) NOT BETWEEN 3 AND 500 THEN RAISE EXCEPTION 'Disposal reason required' USING ERRCODE='22023'; END IF;
 PERFORM pg_advisory_xact_lock_shared(hashtextextended('documents.legal-holds',0));
 PERFORM pg_advisory_xact_lock(hashtextextended('documents.export:'||p_request,0));
 IF EXISTS(SELECT 1 FROM documents.data_export_disposals WHERE request_id=p_request) THEN RETURN jsonb_build_object('requestId',p_request,'status','ALREADY_DISPOSED'); END IF;
 SELECT * INTO x FROM documents.data_exports WHERE request_id=p_request;
 IF NOT FOUND THEN RAISE EXCEPTION 'Export unavailable' USING ERRCODE='P0002'; END IF;
 IF x.retain_until>today THEN
  PERFORM documents.audit(p_actor,p_person,'EXPORT_DISPOSE','RESTRICTED','RETENTION_UNTIL_'||x.retain_until);
  RETURN jsonb_build_object('requestId',p_request,'status','RESTRICTED_RETENTION','retainUntil',x.retain_until);
 END IF;
 IF documents.person_hold_active(x.person_id) THEN
  PERFORM documents.audit(p_actor,p_person,'EXPORT_DISPOSE','RESTRICTED','LEGAL_HOLD');
  RETURN jsonb_build_object('requestId',p_request,'status','RESTRICTED_LEGAL_HOLD');
 END IF;
 evidence:=jsonb_build_object('source','DOCUMENTS_EXPORT_DISPOSAL_V1','requestId',p_request,'exportDigest',x.digest,'policyId',x.retention_policy_id,'retainUntil',x.retain_until,'businessDate',today,'holdCheck','NO_ACTIVE_HOLD','reason',trim(p_reason),'disposedBy',p_person,'disposedAt',documents.utc_text(stamp));
 INSERT INTO documents.data_export_disposals VALUES(p_request,p_person,p_actor,trim(p_reason),today,evidence,documents.record_digest(evidence),stamp);
 DELETE FROM documents.data_exports WHERE request_id=p_request;
 PERFORM documents.audit(p_actor,p_person,'EXPORT_DISPOSE','COMPLETED','RETENTION_ENDED');
 RETURN jsonb_build_object('requestId',p_request,'status','DISPOSED','evidenceDigest',documents.record_digest(evidence));
END $$;

-- ===================== documents: data-subject requests =====================

CREATE OR REPLACE FUNCTION documents.submit_data_request(p_actor jsonb,p_person uuid,p_key uuid,p_kind text,p_detail text) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE r documents.data_requests;target uuid:=gen_random_uuid();BEGIN
 PERFORM documents.customer_actor(p_actor,p_person);
 IF p_key IS NULL OR p_kind NOT IN ('ACCESS','CORRECTION','DELETION','RESTRICTION','EXPORT') OR length(coalesce(p_detail,''))>500 THEN RAISE EXCEPTION 'Invalid data request' USING ERRCODE='22023'; END IF;
 SELECT * INTO r FROM documents.data_requests WHERE issuer=p_actor->>'issuer' AND subject=p_actor->>'subject' AND client_id=p_actor->>'clientId' AND request_key=p_key;
 IF FOUND THEN
  IF r.kind<>p_kind OR r.detail<>coalesce(p_detail,'') THEN RAISE EXCEPTION 'Data request key conflict'; END IF;
  RETURN documents.data_request_json(r,false);
 END IF;
 INSERT INTO documents.data_requests VALUES(target,p_actor->>'issuer',p_actor->>'subject',p_actor->>'clientId',p_key,p_person,p_kind,coalesce(p_detail,''),'AUTHENTICATED_CUSTOMER_SESSION',p_actor,clock_timestamp()) RETURNING * INTO r;
 PERFORM documents.audit(p_actor,p_person,'DATA_REQUEST','CREATED',p_kind);
 RETURN documents.data_request_json(r,false);
END $$;
-- The restriction effects in data's tables and the personal-data export still cross schemas (step 4C).
CREATE FUNCTION documents.process_data_request(p_actor jsonb,p_person uuid,p_request uuid,p_granted text[]) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE r documents.data_requests;v documents.statement_versions;items jsonb:='[]';item jsonb;status text;allowed integer:=0;restricted integer:=0;outcome text;
 export jsonb;policy documents.retention_policies;stamp timestamptz:=clock_timestamp();restricted_purpose text;
BEGIN
 PERFORM documents.require_records_actor(p_actor,p_person,ARRAY['records_officer'],p_granted);
 PERFORM pg_advisory_xact_lock(hashtextextended('documents.data-request:'||p_request,0));
 SELECT * INTO r FROM documents.data_requests WHERE id=p_request;
 IF NOT FOUND THEN RAISE EXCEPTION 'Data request unavailable' USING ERRCODE='P0002'; END IF;
 IF r.person_id=p_person THEN RAISE EXCEPTION 'Independent processing required'; END IF;
 IF EXISTS(SELECT 1 FROM documents.data_request_outcomes WHERE request_id=r.id) THEN RETURN documents.data_request_json(r,true); END IF;
 IF r.kind IN ('ACCESS','CORRECTION','DELETION') THEN
  FOR v IN SELECT * FROM documents.statement_versions s WHERE r.person_id=ANY(s.owners) OR documents.is_owner(s.account_id,r.person_id) ORDER BY s.account_id,s.period_start,s.version LOOP
   IF r.kind='ACCESS' THEN
    status:=CASE WHEN EXISTS(SELECT 1 FROM documents.statement_disposals WHERE version_id=v.id) THEN 'ALREADY_DISPOSED' ELSE 'INCLUDED' END;
    item:=jsonb_build_object('status',status);
   ELSIF r.kind='DELETION' THEN
    item:=documents.dispose_statement_internal(p_actor,p_person,v.id,'Verified customer deletion request',r.id);status:=item->>'status';
   ELSE
    status:='RESTRICTED_FINANCIAL_RECORD';
    item:=jsonb_build_object('status',status,'note','Statements reproduce immutable Core journal facts. Errors are corrected by linked journals and a superseding statement version.');
   END IF;
   IF status IN ('INCLUDED','DISPOSED','ALREADY_DISPOSED') THEN allowed:=allowed+1; ELSE restricted:=restricted+1; END IF;
   items:=items||(jsonb_build_object('recordClass','STATEMENT','versionId',v.id,'accountId',v.account_id,'periodStart',v.period_start,'version',v.version)||item);
  END LOOP;
  IF r.kind<>'ACCESS' THEN
   items:=items||jsonb_build_object('recordClass','CORE_JOURNAL','status','RESTRICTED_RETENTION','note','Native financial journals are immutable Core records outside document disposal.');
   restricted:=restricted+1;
  END IF;
 ELSIF r.kind='RESTRICTION' THEN
  FOREACH restricted_purpose IN ARRAY ARRAY['MARKETING','ANALYTICS'] LOOP
   INSERT INTO data.processing_restrictions VALUES(r.person_id,restricted_purpose,r.id,stamp) ON CONFLICT DO NOTHING;
   items:=items||jsonb_build_object('recordClass',restricted_purpose||'_USE','status','APPLIED');allowed:=allowed+1;
  END LOOP;
  INSERT INTO data.notification_preferences VALUES(r.person_id,'MARKETING',false,p_actor,stamp) ON CONFLICT(person_id,purpose) DO UPDATE SET enabled=false,actor_context=EXCLUDED.actor_context,updated_at=EXCLUDED.updated_at;
  INSERT INTO data.notification_preference_history(person_id,purpose,enabled,actor_context) VALUES(r.person_id,'MARKETING',false,p_actor);
  items:=items||jsonb_build_object('recordClass','SERVICE_AND_SECURITY_NOTICES','status','RESTRICTED_LEGAL_BASIS','note','Security and service notices are required to operate the account.');
  items:=items||jsonb_build_object('recordClass','CORE_JOURNAL','status','RESTRICTED_RETENTION','note','Financial records continue to be processed to provide the account.');
  restricted:=restricted+2;
 ELSE
  items:=jsonb_build_array(jsonb_build_object('recordClass','PERSONAL_DATA','status','INCLUDED'),
   jsonb_build_object('recordClass','IDENTITY_EVIDENCE','status','RESTRICTED_EVIDENCE','note','Released only through a supervised support review.'));
  allowed:=1;restricted:=1;
 END IF;
 outcome:=CASE WHEN restricted=0 THEN 'ALLOWED' WHEN allowed=0 THEN 'RESTRICTED' ELSE 'PARTIALLY_RESTRICTED' END;
 INSERT INTO documents.data_request_outcomes VALUES(r.id,p_person,p_actor,outcome,items,documents.record_digest(jsonb_build_object('requestId',r.id,'outcome',outcome,'items',items)),stamp);
 IF r.kind IN ('ACCESS','EXPORT') THEN
  SELECT * INTO STRICT policy FROM documents.retention_policies WHERE record_class='DATA_EXPORT' AND effective_from<=documents.records_today() ORDER BY version DESC LIMIT 1;
  IF r.kind='ACCESS' THEN
   export:=jsonb_build_object('formatVersion',1,'source','DOCUMENTS_DATA_EXPORT_V1','label','SYNTHETIC_TST','requestId',r.id,'generatedAt',documents.utc_text(stamp),
    'statements',coalesce((SELECT jsonb_agg(x-'status' ORDER BY x->>'accountId',x->>'periodStart',(x->>'version')::int) FROM jsonb_array_elements(items) x WHERE x->>'status'='INCLUDED'),'[]'::jsonb),
    'retrieval','Each listed statement is retrieved separately through an authenticated single-use link.');
  ELSE
   export:=documents.personal_data_export(r.id,r.person_id);
  END IF;
  INSERT INTO documents.data_exports VALUES(r.id,r.person_id,export,documents.record_digest(export),policy.id,documents.records_today()+policy.retain_days,stamp);
 END IF;
 PERFORM documents.audit(p_actor,p_person,'DATA_REQUEST_PROCESSED','COMPLETED',r.kind||'_'||outcome);
 RETURN documents.data_request_json(r,true);
END $$;

-- ===================== superseded signatures =====================

CREATE OR REPLACE FUNCTION documents.require_records_actor(p_actor jsonb,p_person uuid,p_roles text[]) RETURNS void LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,documents AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the role grants controls returned (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION documents.statement_actor(p_actor jsonb,p_person uuid,p_staff boolean) RETURNS void LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,documents AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the role grants controls returned (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION documents.statement_readiness(p_account uuid,p_start date) RETURNS jsonb LANGUAGE plpgsql STABLE SET search_path=pg_catalog,documents AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the ledger''s periodic status (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION documents.statement_snapshot(p_account uuid,p_start date,p_finish date) RETURNS jsonb LANGUAGE plpgsql STABLE SET search_path=pg_catalog,documents AS $$
BEGIN RAISE EXCEPTION 'Superseded: the ledger serves the statement source (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION documents.generate_statement_internal(p_actor jsonb,p_person uuid,p_account uuid,p_start date) RETURNS jsonb LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,documents AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the ledger''s statement source (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION documents.generate_statement(p_actor jsonb,p_person uuid,p_account uuid,p_start date,p_staff boolean) RETURNS jsonb LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,documents AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the role grants and the ledger''s statement source (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION documents.generate_due_statements(p_limit integer) RETURNS integer LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,documents AS $$
BEGIN RAISE EXCEPTION 'Superseded: due_statement_accounts and generate_due_statement (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION documents.statement_link(p_actor jsonb,p_person uuid,p_version uuid,p_staff boolean) RETURNS jsonb LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,documents AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the role grants controls returned (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION documents.redeem_statement_link(p_actor jsonb,p_person uuid,p_token text,p_staff boolean) RETURNS jsonb LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,documents AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the role grants controls returned (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION documents.account_statement_periods(p_account uuid,p_staff boolean) RETURNS jsonb LANGUAGE plpgsql STABLE SET search_path=pg_catalog,documents AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the ledger''s periodic status (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION documents.customer_documents(p_actor jsonb,p_person uuid) RETURNS jsonb LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,documents AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the ledger''s periodic status (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION documents.staff_documents(p_actor jsonb,p_person uuid,p_account uuid) RETURNS jsonb LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,documents AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the role grants and the ledger''s periodic status (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION documents.staff_data_requests(p_actor jsonb,p_person uuid) RETURNS jsonb LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,documents AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the role grants controls returned (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION documents.place_legal_hold(p_actor jsonb,p_person uuid,p_key uuid,p_data jsonb) RETURNS jsonb LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,documents AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the role grants and person check controls returned (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION documents.release_legal_hold(p_actor jsonb,p_person uuid,p_hold uuid,p_reason text) RETURNS jsonb LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,documents AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the role grants controls returned (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION documents.dispose_statement(p_actor jsonb,p_person uuid,p_version uuid,p_reason text) RETURNS jsonb LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,documents AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the role grants controls returned (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION documents.dispose_data_export(p_actor jsonb,p_person uuid,p_request uuid,p_reason text) RETURNS jsonb LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,documents AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the role grants controls returned (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION documents.process_data_request(p_actor jsonb,p_person uuid,p_request uuid) RETURNS jsonb LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,documents AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the role grants controls returned (P5)' USING ERRCODE='0A000'; END $$;
REVOKE ALL ON FUNCTION documents.require_records_actor(jsonb,uuid,text[]),documents.statement_actor(jsonb,uuid,boolean),documents.statement_readiness(uuid,date),
 documents.statement_snapshot(uuid,date,date),documents.generate_statement_internal(jsonb,uuid,uuid,date),documents.generate_statement(jsonb,uuid,uuid,date,boolean),
 documents.generate_due_statements(integer),documents.statement_link(jsonb,uuid,uuid,boolean),documents.redeem_statement_link(jsonb,uuid,text,boolean),
 documents.account_statement_periods(uuid,boolean),documents.customer_documents(jsonb,uuid),documents.staff_documents(jsonb,uuid,uuid),documents.staff_data_requests(jsonb,uuid),
 documents.place_legal_hold(jsonb,uuid,uuid,jsonb),documents.release_legal_hold(jsonb,uuid,uuid,text),documents.dispose_statement(jsonb,uuid,uuid,text),
 documents.dispose_data_export(jsonb,uuid,uuid,text),documents.process_data_request(jsonb,uuid,uuid) FROM PUBLIC,bank_documents;

REVOKE ALL ON FUNCTION documents.record_account(jsonb),documents.person_accounts(uuid),documents.require_records_actor(jsonb,uuid,text[],text[]),
 documents.customer_actor(jsonb,uuid),documents.statement_actor(jsonb,uuid,boolean,text[]),documents.statement_readiness(uuid,date,jsonb),
 documents.generate_statement_internal(jsonb,uuid,uuid,date,jsonb),documents.generate_statement(jsonb,uuid,uuid,date,boolean,text[],jsonb),
 documents.due_statement_accounts(jsonb,integer),documents.generate_due_statement(uuid,date,jsonb,text),documents.statement_link(jsonb,uuid,uuid,boolean,text[]),
 documents.redeem_statement_link(jsonb,uuid,text,boolean,text[]),documents.account_statement_periods(uuid,boolean,jsonb),documents.customer_documents(jsonb,uuid,jsonb),
 documents.staff_documents(jsonb,uuid,uuid,text[],jsonb),documents.staff_data_requests(jsonb,uuid,text[]),documents.place_legal_hold(jsonb,uuid,uuid,jsonb,text[],boolean),
 documents.release_legal_hold(jsonb,uuid,uuid,text,text[]),documents.dispose_statement(jsonb,uuid,uuid,text,text[]),documents.dispose_data_export(jsonb,uuid,uuid,text,text[]),
 documents.process_data_request(jsonb,uuid,uuid,text[]) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION documents.record_account(jsonb),documents.person_accounts(uuid),documents.statement_readiness(uuid,date,jsonb),
 documents.generate_statement(jsonb,uuid,uuid,date,boolean,text[],jsonb),documents.due_statement_accounts(jsonb,integer),documents.generate_due_statement(uuid,date,jsonb,text),
 documents.statement_link(jsonb,uuid,uuid,boolean,text[]),documents.redeem_statement_link(jsonb,uuid,text,boolean,text[]),documents.customer_documents(jsonb,uuid,jsonb),
 documents.staff_documents(jsonb,uuid,uuid,text[],jsonb),documents.staff_data_requests(jsonb,uuid,text[]),documents.place_legal_hold(jsonb,uuid,uuid,jsonb,text[],boolean),
 documents.release_legal_hold(jsonb,uuid,uuid,text,text[]),documents.dispose_statement(jsonb,uuid,uuid,text,text[]),documents.dispose_data_export(jsonb,uuid,uuid,text,text[]),
 documents.process_data_request(jsonb,uuid,uuid,text[]) TO bank_documents;
