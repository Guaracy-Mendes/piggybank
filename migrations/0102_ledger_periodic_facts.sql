-- P5 step 9C (ADR 0003): the ledger's periodic activation chain uses its own records and its owners' facts.
--
-- Activating, finalizing, posting and stopping a periodic enrollment read documents' consents, withdrawals and
-- published offers (and documents' actor and Finance checks over controls' tables), controls' change proposals and
-- finance's chart versions. Instead:
--  * documents answers with the consent's facts (documents.periodic_consent_facts: the consent, its published offer
--    and any withdrawal, integrity-checked by documents; `GET /internal/v1/documents/periodic-consents/{id}`, or in
--    process). The ledger records the consent in its own projection (core.periodic_consents) after checking its
--    digests; consents never change. Existing consents were copied once;
--  * the ledger holds the activation/withdrawal ordering: before documents records a withdrawal it asks the ledger to
--    block activation (core.block_periodic_activation, refused once activated), and activation refuses a blocked
--    consent, under the same (account, offer) lock as before (core.periodic_consent_withdrawals). A withdrawal in
--    documents' facts blocks too. Existing withdrawals were copied once;
--  * the consent view finance shows (status PENDING_ACTIVATION, WITHDRAWN, ACTIVE, PAUSED) is composed by the ledger
--    from documents' facts and its own activations and blocks (core.periodic_consent_view);
--  * staff checks use core's person-link projection (9A) and the Finance standing controls reports (9B);
--  * the activation approval is controls' change record reported for the transaction (9B);
--  * finance presents its chart versions with an activation or posting (`bank.finance_charts`); the ledger picks the
--    one in effect at its periodic clock, as before;
--  * the offer material's policy must be the ledger's own published policy (the rendering of the terms is documents');
--  * documents' facts are digested with its own canonical JSON (documents.record_digest, the same algorithm).
--
-- Cross-schema foreign keys from core.periodic_activations to documents' consents and offers remain (the rows are
-- immutable); they go with the per-service database split.

-- ===================== documents' facts =====================

-- The consent's facts for the ledger: the consent, its published offer and any withdrawal, after documents' own
-- integrity checks; NULL when there is no such consent.
CREATE FUNCTION documents.periodic_consent_facts(p_consent uuid) RETURNS jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE c documents.periodic_enrollment_consents;w documents.periodic_enrollment_withdrawals;o documents.periodic_offers;material jsonb;proof jsonb;
BEGIN
 SELECT * INTO c FROM documents.periodic_enrollment_consents WHERE id=p_consent;IF NOT FOUND THEN RETURN NULL; END IF;
 material:=c.document->'offer'->'material';
 IF documents.record_digest(c.document) IS DISTINCT FROM c.digest
 OR c.document->>'id' IS DISTINCT FROM c.id::text OR c.document->>'accountId' IS DISTINCT FROM c.account_id::text OR material->>'id' IS DISTINCT FROM c.offer_id::text
 OR (c.document->>'acceptedAt')::timestamptz IS DISTINCT FROM c.accepted_at OR c.document->>'kind' IS DISTINCT FROM 'PERIODIC_ENROLLMENT_CONSENT'
 OR c.document->>'attributionDigest' IS DISTINCT FROM documents.record_digest(jsonb_build_object('id',c.id,'personId',c.person_id,'actor',c.actor_context))
 OR documents.record_digest(material) IS DISTINCT FROM c.document->'offer'->>'digest' OR documents.record_digest(material->'policy') IS DISTINCT FROM material->>'policyDigest'
 THEN RAISE EXCEPTION 'Consent integrity conflict'; END IF;
 SELECT * INTO w FROM documents.periodic_enrollment_withdrawals WHERE consent_id=c.id;
 IF FOUND AND (documents.record_digest(w.document) IS DISTINCT FROM w.digest
  OR w.document->>'id' IS DISTINCT FROM w.id::text OR w.document->>'consentId' IS DISTINCT FROM c.id::text OR w.document->>'consentDigest' IS DISTINCT FROM c.digest OR (w.document->>'withdrawnAt')::timestamptz IS DISTINCT FROM w.withdrawn_at OR w.person_id IS DISTINCT FROM c.person_id
  OR w.document->>'attributionDigest' IS DISTINCT FROM documents.record_digest(jsonb_build_object('id',w.id,'personId',w.person_id,'actor',w.actor_context))) THEN RAISE EXCEPTION 'Withdrawal integrity conflict'; END IF;
 SELECT * INTO STRICT o FROM documents.periodic_offers WHERE id=c.offer_id;
 proof:=jsonb_build_object('id',o.id,'digest',o.digest,'makerPerson',o.maker_person,'checkerPerson',o.checker_person,'publishedAt',to_char(o.published_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'));
 IF o.material->>'id' IS DISTINCT FROM o.id::text OR o.material->>'productVersionId' IS DISTINCT FROM o.product_version_id::text OR o.material->'policy'->>'id' IS DISTINCT FROM o.policy_id::text
 OR documents.record_digest(o.material) IS DISTINCT FROM o.digest OR documents.record_digest(o.material->'policy') IS DISTINCT FROM o.material->>'policyDigest'
 OR documents.record_digest(proof) IS DISTINCT FROM o.publication_digest THEN RAISE EXCEPTION 'Published offer integrity conflict'; END IF;
 RETURN jsonb_build_object('id',c.id,'accountId',c.account_id,'offerId',c.offer_id,'personId',c.person_id,'actorContext',c.actor_context,'document',c.document,'digest',c.digest,
  'acceptedAt',to_char(c.accepted_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),
  'offer',jsonb_build_object('material',o.material,'digest',o.digest,'publishedAt',proof->>'publishedAt','publicationDigest',o.publication_digest),
  'withdrawal',w.document,'withdrawalDigest',w.digest);
END $$;

REVOKE ALL ON FUNCTION documents.periodic_consent_facts(uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION documents.periodic_consent_facts(uuid) TO bank_documents;

-- ===================== the ledger's records =====================

CREATE TABLE core.periodic_consents(id uuid PRIMARY KEY,account_id uuid NOT NULL,offer_id uuid NOT NULL,person_id uuid NOT NULL,actor_context jsonb NOT NULL,
 document jsonb NOT NULL,digest text NOT NULL,accepted_at timestamptz NOT NULL,offer jsonb NOT NULL,recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),UNIQUE(account_id,offer_id));
CREATE TRIGGER immutable_periodic_consents BEFORE UPDATE OR DELETE OR TRUNCATE ON core.periodic_consents FOR EACH STATEMENT EXECUTE FUNCTION core.immutable_journal();
CREATE TABLE core.periodic_consent_withdrawals(consent_id uuid PRIMARY KEY REFERENCES core.periodic_consents(id),recorded_at timestamptz NOT NULL DEFAULT clock_timestamp());
CREATE TRIGGER immutable_periodic_consent_withdrawals BEFORE UPDATE OR DELETE OR TRUNCATE ON core.periodic_consent_withdrawals FOR EACH STATEMENT EXECUTE FUNCTION core.immutable_journal();
REVOKE ALL ON core.periodic_consents,core.periodic_consent_withdrawals FROM bank_core;
GRANT SELECT ON core.periodic_consents,core.periodic_consent_withdrawals TO bank_core;

INSERT INTO core.periodic_consents(id,account_id,offer_id,person_id,actor_context,document,digest,accepted_at,offer)
 SELECT c.id,c.account_id,c.offer_id,c.person_id,c.actor_context,c.document,c.digest,c.accepted_at,c.document->'offer' FROM documents.periodic_enrollment_consents c ON CONFLICT DO NOTHING;
INSERT INTO core.periodic_consent_withdrawals(consent_id) SELECT consent_id FROM documents.periodic_enrollment_withdrawals ON CONFLICT DO NOTHING;

-- Records documents' facts for a consent (idempotent) and returns the recorded consent. Takes the consent's
-- (account, offer) lock; a withdrawal in the facts blocks activation (refused once activated).
CREATE FUNCTION core.record_periodic_consent(p_facts jsonb) RETURNS core.periodic_consents
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE c core.periodic_consents;d jsonb:=p_facts->'document';material jsonb;id_value uuid;BEGIN
 IF jsonb_typeof(p_facts) IS DISTINCT FROM 'object' OR jsonb_typeof(d) IS DISTINCT FROM 'object' OR jsonb_typeof(p_facts->'offer') IS DISTINCT FROM 'object' THEN
  RAISE EXCEPTION 'Consent facts required' USING ERRCODE='22023'; END IF;
 id_value:=(p_facts->>'id')::uuid;material:=d->'offer'->'material';
 IF encode(sha256(convert_to(core.periodic_policy_canonical(d),'UTF8')),'hex') IS DISTINCT FROM p_facts->>'digest'
 OR d->>'id' IS DISTINCT FROM id_value::text OR d->>'accountId' IS DISTINCT FROM p_facts->>'accountId' OR material->>'id' IS DISTINCT FROM p_facts->>'offerId'
 OR (d->>'acceptedAt')::timestamptz IS DISTINCT FROM (p_facts->>'acceptedAt')::timestamptz OR d->>'kind' IS DISTINCT FROM 'PERIODIC_ENROLLMENT_CONSENT'
 OR d->>'attributionDigest' IS DISTINCT FROM encode(sha256(convert_to(core.periodic_policy_canonical(jsonb_build_object('id',id_value,'personId',(p_facts->>'personId')::uuid,'actor',p_facts->'actorContext')),'UTF8')),'hex')
 OR encode(sha256(convert_to(core.periodic_policy_canonical(material),'UTF8')),'hex') IS DISTINCT FROM d->'offer'->>'digest'
 OR encode(sha256(convert_to(core.periodic_policy_canonical(material->'policy'),'UTF8')),'hex') IS DISTINCT FROM material->>'policyDigest'
 THEN RAISE EXCEPTION 'Consent integrity conflict'; END IF;
 PERFORM pg_advisory_xact_lock(hashtextextended(jsonb_build_array((p_facts->>'accountId')::uuid,(p_facts->>'offerId')::uuid)::text,204));
 INSERT INTO core.periodic_consents(id,account_id,offer_id,person_id,actor_context,document,digest,accepted_at,offer)
 VALUES(id_value,(p_facts->>'accountId')::uuid,(p_facts->>'offerId')::uuid,(p_facts->>'personId')::uuid,p_facts->'actorContext',d,p_facts->>'digest',(p_facts->>'acceptedAt')::timestamptz,p_facts->'offer')
 ON CONFLICT DO NOTHING;
 SELECT * INTO c FROM core.periodic_consents WHERE id=id_value;
 IF NOT FOUND OR c.digest IS DISTINCT FROM p_facts->>'digest' OR c.person_id IS DISTINCT FROM (p_facts->>'personId')::uuid OR c.offer IS DISTINCT FROM p_facts->'offer' THEN
  RAISE EXCEPTION 'Consent identity conflict' USING ERRCODE='23505'; END IF;
 IF jsonb_typeof(p_facts->'withdrawal')='object' THEN
  IF p_facts->'withdrawal'->>'consentId' IS DISTINCT FROM c.id::text OR p_facts->'withdrawal'->>'consentDigest' IS DISTINCT FROM c.digest THEN RAISE EXCEPTION 'Withdrawal integrity conflict'; END IF;
  IF EXISTS(SELECT 1 FROM core.periodic_activations WHERE consent_id=c.id) THEN RAISE EXCEPTION 'Activated consent cannot have a pending withdrawal'; END IF;
  INSERT INTO core.periodic_consent_withdrawals(consent_id) VALUES(c.id) ON CONFLICT DO NOTHING;
 END IF;
 RETURN c;
END $$;

-- Before documents records a withdrawal: blocks the consent's activation, or refuses when it is already activated.
CREATE FUNCTION core.block_periodic_activation(p_facts jsonb) RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE c core.periodic_consents;BEGIN
 c:=core.record_periodic_consent(p_facts);
 IF EXISTS(SELECT 1 FROM core.periodic_activations WHERE consent_id=c.id) THEN RAISE EXCEPTION 'Active enrollment requires Finance suspension; pending withdrawal is unavailable'; END IF;
 INSERT INTO core.periodic_consent_withdrawals(consent_id) VALUES(c.id) ON CONFLICT DO NOTHING;
 RETURN true;
END $$;

-- The consent view finance shows, composed from documents' facts and the ledger's activations and blocks.
CREATE FUNCTION core.periodic_consent_view(p_facts jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE c core.periodic_consents;aid uuid;activation jsonb;stopped boolean;withdrawn boolean;BEGIN
 c:=core.record_periodic_consent(p_facts);
 withdrawn:=EXISTS(SELECT 1 FROM core.periodic_consent_withdrawals WHERE consent_id=c.id);
 SELECT id INTO aid FROM core.periodic_activations WHERE consent_id=c.id;
 IF aid IS NOT NULL THEN
  IF withdrawn THEN RAISE EXCEPTION 'Activated consent cannot have a pending withdrawal';END IF;
  activation:=core.periodic_activation_receipt(aid);stopped:=(activation->>'stopped')::boolean;
 END IF;
 RETURN jsonb_build_object('consent',c.document,'consentDigest',c.digest,'withdrawal',p_facts->'withdrawal','withdrawalDigest',p_facts->'withdrawalDigest','activation',activation,
  'status',CASE WHEN withdrawn THEN 'WITHDRAWN' WHEN aid IS NULL THEN 'PENDING_ACTIVATION' WHEN stopped THEN 'PAUSED' ELSE 'ACTIVE' END,
  'financialActivation',CASE WHEN aid IS NULL THEN 'DISABLED' WHEN stopped THEN 'PAUSED' ELSE 'ENABLED' END);
END $$;

-- ===================== reported facts =====================

-- Controls' change record p_id reported for the transaction when it is of kind p_kind; NULL otherwise.
CREATE FUNCTION core.reported_change(p_id uuid,p_kind text) RETURNS jsonb
LANGUAGE plpgsql STABLE SET search_path=pg_catalog AS $$
DECLARE f jsonb:=nullif(current_setting('bank.ledger_approval',true),'')::jsonb;BEGIN
 IF f IS NULL OR jsonb_typeof(f) IS DISTINCT FROM 'object' OR f->>'kind' IS DISTINCT FROM p_kind OR jsonb_typeof(f->'change') IS DISTINCT FROM 'object'
  OR f->'change'->>'id' IS DISTINCT FROM p_id::text THEN RETURN NULL; END IF;
 RETURN f->'change';
END $$;

-- The synthetic chart version in effect at p_at among those finance presented for the transaction.
CREATE FUNCTION core.finance_chart(p_at timestamptz) RETURNS jsonb
LANGUAGE plpgsql STABLE SET search_path=pg_catalog AS $$
DECLARE f jsonb:=nullif(current_setting('bank.finance_charts',true),'')::jsonb;result jsonb;BEGIN
 IF f IS NULL OR jsonb_typeof(f) IS DISTINCT FROM 'array' THEN RETURN NULL; END IF;
 SELECT v INTO result FROM jsonb_array_elements(f) v
  WHERE v->>'code'='synthetic-chart-v1' AND (v->>'effectiveFrom')::date<=(p_at AT TIME ZONE 'UTC')::date AND (v->>'effectiveUntil')::date>(p_at AT TIME ZONE 'UTC')::date
  ORDER BY (v->>'version')::integer DESC LIMIT 1;
 RETURN result;
END $$;

-- A current Finance staff member acting for p_person: workforce trust, core's link projection, a client, and the
-- finance_adjuster role with review queue membership controls reported.
CREATE FUNCTION core.periodic_staff(p_actor jsonb,p_person uuid) RETURNS void
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,core AS $$ BEGIN
 IF p_actor->>'trust' IS DISTINCT FROM 'WORKFORCE' THEN RAISE EXCEPTION 'Current trust context required'; END IF;
 IF p_person IS NULL OR NOT EXISTS(SELECT 1 FROM core.identity_people WHERE issuer=p_actor->>'issuer' AND subject=p_actor->>'subject' AND person_id=p_person) THEN RAISE EXCEPTION 'Current canonical identity required'; END IF;
 IF coalesce(length(p_actor->>'clientId'),0) NOT BETWEEN 1 AND 256 THEN RAISE EXCEPTION 'Current client required'; END IF;
 IF NOT core.finance_standing(p_person,false,true) THEN RAISE EXCEPTION 'Current Finance role required'; END IF;
END $$;

-- ===================== the activation chain =====================

CREATE OR REPLACE FUNCTION core.periodic_activation_receipt(p_id uuid) RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE a core.periodic_activations;
BEGIN SELECT * INTO STRICT a FROM core.periodic_activations WHERE id=p_id;
 IF encode(sha256(convert_to(core.periodic_policy_canonical(a.document),'UTF8')),'hex') IS DISTINCT FROM a.digest OR a.document->>'id' IS DISTINCT FROM a.id::text OR a.document->>'accountId' IS DISTINCT FROM a.account_id::text OR a.document->>'counterAccountId' IS DISTINCT FROM a.counter_account_id::text OR a.document->'policy'->>'id' IS DISTINCT FROM a.policy_id::text OR a.document->>'detailsDigest' IS DISTINCT FROM a.details_digest
 OR a.document->>'consentId' IS DISTINCT FROM a.consent_id::text OR a.document->>'consentDigest' IS DISTINCT FROM a.details->>'consentDigest' OR a.document->>'firstPeriodStart' IS DISTINCT FROM to_char(a.first_period_start,'YYYY-MM-DD') OR (a.document->>'activatedAt')::timestamptz IS DISTINCT FROM a.activated_at OR a.document->'policy' IS DISTINCT FROM (SELECT c.document->'offer'->'material'->'policy' FROM core.periodic_consents c WHERE c.id=a.consent_id) OR a.document->>'policyDigest' IS DISTINCT FROM encode(sha256(convert_to(core.periodic_policy_canonical(a.document->'policy'),'UTF8')),'hex') OR a.details_digest IS DISTINCT FROM encode(sha256(convert_to(core.periodic_policy_canonical(a.details),'UTF8')),'hex')
 OR a.document->>'authorityDigest' IS DISTINCT FROM encode(sha256(convert_to(core.periodic_policy_canonical(jsonb_build_object('id',a.id,'personId',a.person_id,'maker',a.maker_person,'checker',a.checker_person,'actor',a.actor_context)),'UTF8')),'hex') THEN RAISE EXCEPTION 'Activation integrity conflict';END IF;
 RETURN jsonb_build_object('activation',a.document,'digest',a.digest,'stopped',EXISTS(SELECT 1 FROM core.periodic_activation_stops WHERE activation_id=a.id));END $$;

CREATE OR REPLACE FUNCTION core.activate_periodic(p_details jsonb,p_actor jsonb,p_person uuid) RETURNS uuid LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,core AS $$
<<activate_cmd>>
DECLARE c core.periodic_consents;saved core.periodic_activations;approval jsonb;checker uuid;material jsonb;policy jsonb;chart jsonb;expected_class text;chart_account text;activation_key uuid:=(p_details->>'id')::uuid;counter_id uuid:=(p_details->>'counterAccountId')::uuid;stamp timestamptz;first_date date;finish date;doc jsonb;
BEGIN
 SELECT * INTO STRICT c FROM core.periodic_consents WHERE id=(p_details->>'consentId')::uuid;
 PERFORM pg_advisory_xact_lock(hashtextextended(jsonb_build_array(c.account_id,c.offer_id)::text,204));
 PERFORM 1 FROM core.ledger_accounts WHERE id IN(c.account_id,counter_id) ORDER BY id FOR UPDATE;
 PERFORM core.periodic_staff(p_actor,p_person);
 SELECT * INTO saved FROM core.periodic_activations WHERE core.periodic_activations.id=activate_cmd.activation_key;
 IF FOUND THEN IF saved.details IS DISTINCT FROM p_details OR saved.maker_person IS DISTINCT FROM p_person THEN RAISE EXCEPTION 'Activation replay scope conflict';END IF;PERFORM core.periodic_activation_receipt(activation_key);RETURN activation_key;END IF;
 material:=c.document->'offer'->'material';policy:=material->'policy';
 IF EXISTS(SELECT 1 FROM core.periodic_consent_withdrawals WHERE consent_id=c.id) OR EXISTS(SELECT 1 FROM core.periodic_activations WHERE consent_id=c.id)
 OR c.digest IS DISTINCT FROM p_details->>'consentDigest' OR (SELECT count(*) FROM jsonb_object_keys(p_details))<>4 OR activation_key IS NULL OR activation_key='00000000-0000-0000-0000-000000000000'::uuid
 OR c.offer IS DISTINCT FROM c.document->'offer'
 OR NOT EXISTS(SELECT 1 FROM core.periodic_policies p WHERE p.id=(policy->>'id')::uuid AND p.document=policy AND p.digest=material->>'policyDigest' AND p.product_version_id=(material->>'productVersionId')::uuid)
 THEN RAISE EXCEPTION 'Exact unwithdrawn consent and published offer required'; END IF;
 IF NOT EXISTS(SELECT 1 FROM core.account_relationships WHERE account_id=c.account_id AND person_id=c.person_id AND kind='OWNER' AND revoked_at IS NULL) OR (SELECT count(*) FROM core.account_relationships WHERE account_id=c.account_id AND kind='OWNER' AND revoked_at IS NULL)<>1
 OR NOT EXISTS(SELECT 1 FROM core.account_registry WHERE core.account_registry.id=c.account_id AND product_version_id=(material->>'productVersionId')::uuid) OR NOT EXISTS(SELECT 1 FROM core.ledger_accounts WHERE core.ledger_accounts.id=c.account_id AND kind='CUSTOMER' AND state='ACTIVE') OR NOT EXISTS(SELECT 1 FROM core.ledger_accounts WHERE core.ledger_accounts.id=counter_id AND kind='CONTROL' AND state='ACTIVE' AND NOT debit_blocked AND NOT credit_blocked) THEN RAISE EXCEPTION 'Current eligible account and explicit control counter-account required'; END IF;
 approval:=core.reported_change(activation_key,'PERIODIC_ACTIVATION');checker:=(approval->>'checkerPerson')::uuid;
 IF approval IS NULL OR approval->>'resourceId' IS DISTINCT FROM c.id::text OR approval->>'digest' IS DISTINCT FROM encode(sha256(convert_to(core.periodic_policy_canonical(p_details),'UTF8')),'hex') OR approval->>'makerPerson' IS DISTINCT FROM p_person::text OR checker IS NULL OR checker=p_person OR approval->>'state' IS DISTINCT FROM 'APPROVED' OR NOT coalesce((approval->>'expiresAt')::timestamptz>clock_timestamp(),false) THEN RAISE EXCEPTION 'Current independent exact activation approval required'; END IF;
 IF NOT core.finance_standing(checker,true,true) THEN RAISE EXCEPTION 'Current Finance role required'; END IF;
 stamp:=core.periodic_clock();
 IF policy->'calculation'->>'kind'='MONTHLY_FIXED_FEE' THEN first_date:=greatest((c.document->>'earliestPeriodStart')::date,(date_trunc('month',stamp AT TIME ZONE 'UTC')+interval '1 month')::date);finish:=(first_date+interval '1 month')::date;expected_class:='REVENUE';
 ELSE first_date:=greatest((c.document->>'earliestPeriodStart')::date,(stamp AT TIME ZONE 'UTC')::date+1);finish:=first_date+1;expected_class:='EXPENSE';END IF;
 IF finish>(policy->>'effectiveUntil')::date THEN RAISE EXCEPTION 'No complete activation period remains';END IF;
 chart:=core.finance_chart(stamp);
 chart_account:=chart->'byAccount'->>counter_id::text;IF chart_account IS NULL OR chart->'accounts'->>chart_account IS DISTINCT FROM expected_class THEN RAISE EXCEPTION 'Explicit approved GL counter-account classification required';END IF;
 doc:=jsonb_build_object('id',activation_key,'source','CORE_PERIODIC_ACTIVATION_V1','accountId',c.account_id,'consentId',c.id,'consentDigest',c.digest,'counterAccountId',counter_id,'policy',policy,'policyDigest',material->>'policyDigest','detailsDigest',approval->>'digest','firstPeriodStart',to_char(first_date,'YYYY-MM-DD'),'activatedAt',to_char(stamp AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),'authorityDigest',encode(sha256(convert_to(core.periodic_policy_canonical(jsonb_build_object('id',activation_key,'personId',c.person_id,'maker',p_person,'checker',checker,'actor',p_actor)),'UTF8')),'hex'));
 IF NOT coalesce((approval->>'expiresAt')::timestamptz>clock_timestamp(),false) THEN RAISE EXCEPTION 'Activation approval expired while waiting';END IF;
 INSERT INTO core.periodic_activations VALUES(activation_key,c.id,c.account_id,(policy->>'id')::uuid,c.offer_id,c.person_id,counter_id,p_actor,p_person,checker,p_details,approval->>'digest',first_date,doc,encode(sha256(convert_to(core.periodic_policy_canonical(doc),'UTF8')),'hex'),stamp);
 RETURN activation_key;
END $$;

CREATE OR REPLACE FUNCTION core.finalize_periodic_period(p_activation uuid,p_start date,p_actor jsonb,p_person uuid) RETURNS uuid LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE a core.periodic_activations;f core.periodic_finalizations;policy jsonb;finish date;candidate date;due timestamptz;stamp timestamptz;total numeric;amount numeric;facts jsonb;expected date;target uuid:=gen_random_uuid();doc jsonb;source_count integer;
BEGIN
 SELECT * INTO STRICT a FROM core.periodic_activations WHERE id=p_activation;
 PERFORM pg_advisory_xact_lock(hashtextextended(jsonb_build_array(a.account_id,a.offer_id)::text,204));
 PERFORM 1 FROM core.ledger_accounts WHERE id IN(a.account_id,a.counter_account_id) ORDER BY id FOR UPDATE;
 PERFORM core.periodic_staff(p_actor,p_person);PERFORM core.periodic_activation_receipt(a.id);
 SELECT * INTO f FROM core.periodic_finalizations WHERE activation_id=a.id AND period_start=p_start;
 IF FOUND THEN RETURN f.id;END IF;
 IF EXISTS(SELECT 1 FROM core.periodic_activation_stops WHERE activation_id=a.id) OR EXISTS(SELECT 1 FROM core.periodic_consent_withdrawals WHERE consent_id=a.consent_id)
 OR NOT EXISTS(SELECT 1 FROM core.account_relationships WHERE account_id=a.account_id AND person_id=a.person_id AND kind='OWNER' AND revoked_at IS NULL) OR (SELECT count(*) FROM core.account_relationships WHERE account_id=a.account_id AND kind='OWNER' AND revoked_at IS NULL)<>1 THEN RAISE EXCEPTION 'Current active sole-owner enrollment required';END IF;
 policy:=a.document->'policy';
 IF EXISTS(SELECT 1 FROM core.periodic_finalizations z LEFT JOIN core.periodic_postings p ON p.finalization_id=z.id WHERE z.activation_id=a.id AND p.finalization_id IS NULL) THEN RAISE EXCEPTION 'Complete the original finalized period first';END IF;
 SELECT coalesce(max(period_end),a.first_period_start) INTO expected FROM core.periodic_finalizations WHERE activation_id=a.id;
 IF p_start IS DISTINCT FROM expected THEN RAISE EXCEPTION 'Next sequential economic period required';END IF;
 IF policy->'calculation'->>'kind'='MONTHLY_FIXED_FEE' THEN finish:=(p_start+interval '1 month')::date;ELSE finish:=p_start+1;END IF;
 SELECT d::date INTO candidate FROM generate_series(finish::timestamp,finish::timestamp+interval '14 days',interval '1 day') d WHERE extract(isodow FROM d)::integer IN(SELECT value::integer FROM jsonb_array_elements_text(policy->'calendar'->'businessWeekdays')) AND NOT (policy->'calendar'->'holidays' ? to_char(d::date,'YYYY-MM-DD')) ORDER BY d LIMIT 1;
 due:=(candidate+(policy->'calendar'->>'cutoff')::time) AT TIME ZONE 'UTC';stamp:=core.periodic_clock();
 IF due IS NULL OR finish>(policy->>'effectiveUntil')::date OR due>stamp OR finish>(stamp AT TIME ZONE 'UTC')::date THEN RAISE EXCEPTION USING ERRCODE='P5501',MESSAGE='Whole period must be closed and due';END IF;
 SELECT coalesce(jsonb_agg(jsonb_build_object('batchId',q.id,'businessDate',to_char(q.business_date,'YYYY-MM-DD'),'deltaMinor',q.delta::text,'fingerprint',q.fingerprint) ORDER BY q.business_date,q.created_at,q.id),'[]'::jsonb),coalesce(sum(q.delta::numeric),0),count(*) INTO facts,total,source_count FROM (SELECT j.*,e.delta FROM core.journal_entries e JOIN core.journal_batches j ON j.id=e.batch_id WHERE e.account_id=a.account_id AND j.business_date<finish ORDER BY j.business_date,j.created_at,j.id LIMIT 1001) q;
 IF source_count>1000 THEN RAISE EXCEPTION 'R1 native account history exceeds 1000-fact bound';END IF;
 IF policy->'calculation'->>'kind'='MONTHLY_FIXED_FEE' THEN amount:=(policy->'calculation'->'amount'->>'minorUnits')::numeric;
 ELSE IF total<0 OR total>9223372036854775807 THEN RAISE EXCEPTION 'Representable nonnegative finalized booked basis required';END IF;amount:=trunc((total*(policy->'calculation'->>'annualBasisPoints')::numeric+1825000)/3650000);END IF;
 IF amount<0 OR amount>9223372036854775807 THEN RAISE EXCEPTION 'Representable periodic amount required';END IF;
 doc:=jsonb_build_object('id',target,'source','CORE_ACCOUNT_PERIOD_FINALIZATION_V1','activationId',a.id,'accountId',a.account_id,'policyId',a.policy_id,'periodStart',to_char(p_start,'YYYY-MM-DD'),'periodEnd',to_char(finish,'YYYY-MM-DD'),'dueAt',to_char(due AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),'finalizedAt',to_char(stamp AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),'closingBookedMinor',total::text,'amountMinor',amount::text,'sourceCount',source_count,'sourceFacts',facts,'sourceDigest',encode(sha256(convert_to(core.periodic_policy_canonical(facts),'UTF8')),'hex'));
 INSERT INTO core.periodic_finalizations VALUES(target,a.id,a.account_id,a.policy_id,p_start,finish,doc,encode(sha256(convert_to(core.periodic_policy_canonical(doc),'UTF8')),'hex'),stamp);RETURN target;
END $$;

CREATE OR REPLACE FUNCTION core.post_periodic_period(p_finalization uuid,p_actor jsonb,p_person uuid) RETURNS uuid LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE f core.periodic_finalizations;a core.periodic_activations;existing core.periodic_postings;target uuid;made boolean;amount bigint;delta bigint;chart jsonb;code text;class text;event jsonb;
BEGIN
 SELECT * INTO STRICT f FROM core.periodic_finalizations WHERE id=p_finalization;SELECT * INTO STRICT a FROM core.periodic_activations WHERE id=f.activation_id;
 PERFORM pg_advisory_xact_lock(hashtextextended(jsonb_build_array(a.account_id,a.offer_id)::text,204));
 PERFORM 1 FROM core.ledger_accounts WHERE id IN(a.account_id,a.counter_account_id) ORDER BY id FOR UPDATE;
 PERFORM core.periodic_staff(p_actor,p_person);PERFORM core.periodic_activation_receipt(a.id);
 PERFORM core.periodic_period_receipt(f.id);
 SELECT * INTO existing FROM core.periodic_postings WHERE finalization_id=f.id;IF FOUND THEN RETURN existing.batch_id;END IF;
 IF EXISTS(SELECT 1 FROM core.periodic_activation_stops WHERE activation_id=a.id) OR EXISTS(SELECT 1 FROM core.periodic_consent_withdrawals WHERE consent_id=a.consent_id) OR NOT EXISTS(SELECT 1 FROM core.account_relationships WHERE account_id=a.account_id AND person_id=a.person_id AND kind='OWNER' AND revoked_at IS NULL) OR (SELECT count(*) FROM core.account_relationships WHERE account_id=a.account_id AND kind='OWNER' AND revoked_at IS NULL)<>1 THEN RAISE EXCEPTION 'Current active enrollment required';END IF;
 chart:=core.finance_chart(core.periodic_clock());
 code:=chart->'byAccount'->>a.counter_account_id::text;class:=CASE WHEN a.document->'policy'->'calculation'->>'kind'='MONTHLY_FIXED_FEE' THEN 'REVENUE' ELSE 'EXPENSE' END;
 IF code IS NULL OR chart->'accounts'->>code IS DISTINCT FROM class THEN RAISE EXCEPTION 'Current approved counter-account mapping required';END IF;
 IF NOT EXISTS(SELECT 1 FROM core.ledger_accounts WHERE id=a.account_id AND state='ACTIVE' AND kind='CUSTOMER' AND (CASE WHEN a.document->'policy'->'calculation'->>'kind'='MONTHLY_FIXED_FEE' THEN NOT debit_blocked ELSE NOT credit_blocked END)) THEN RAISE EXCEPTION 'Active customer account required';END IF;
 PERFORM core.periodic_staff(p_actor,p_person);
 amount:=(f.document->>'amountMinor')::bigint;
 IF amount>0 THEN
  delta:=CASE WHEN class='REVENUE' THEN -amount ELSE amount END;
  SELECT r.batch_id,r.created INTO target,made FROM core.post(f.id,CASE WHEN class='REVENUE' THEN 'PERIODIC_FEE' ELSE 'PERIODIC_ACCRUAL' END,jsonb_build_array(jsonb_build_object('accountId',a.account_id,'delta',delta),jsonb_build_object('accountId',a.counter_account_id,'delta',-delta))) r;
 END IF;
 INSERT INTO core.periodic_postings VALUES(f.id,target,clock_timestamp(),amount);
 IF target IS NOT NULL THEN
  event:=jsonb_build_object('eventId',target,'eventType','journal.batch-posted','schemaVersion',1,'producer','core','aggregateId',target,'aggregateVersion',1,'occurredAt',to_char(clock_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),'correlationId',f.id,'causationId',f.id::text,'data',jsonb_build_object('batchId',target,'operationId',f.id));
  INSERT INTO core.outbox(event_id,aggregate_id,aggregate_version,document,fingerprint) VALUES(target,target,1,event,encode(sha256(convert_to(core.periodic_policy_canonical(event),'UTF8')),'hex'));
 END IF;RETURN target;
END $$;

CREATE OR REPLACE FUNCTION core.stop_periodic_activation(p_id uuid,p_actor jsonb,p_person uuid,p_reason text) RETURNS void LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE a core.periodic_activations;
BEGIN SELECT * INTO STRICT a FROM core.periodic_activations WHERE id=p_id;PERFORM pg_advisory_xact_lock(hashtextextended(jsonb_build_array(a.account_id,a.offer_id)::text,204));PERFORM core.periodic_staff(p_actor,p_person);
 IF length(p_reason) NOT BETWEEN 4 AND 240 THEN RAISE EXCEPTION 'Stop reason required';END IF;
 INSERT INTO core.periodic_activation_stops VALUES(gen_random_uuid(),p_id,p_actor,p_reason,clock_timestamp()) ON CONFLICT(activation_id) DO NOTHING;END $$;

REVOKE ALL ON FUNCTION core.record_periodic_consent(jsonb),core.block_periodic_activation(jsonb),core.periodic_consent_view(jsonb),core.reported_change(uuid,text),core.finance_chart(timestamptz),core.periodic_staff(jsonb,uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION core.record_periodic_consent(jsonb),core.block_periodic_activation(jsonb),core.periodic_consent_view(jsonb),core.reported_change(uuid,text),core.finance_chart(timestamptz) TO bank_core;

-- ===================== retired signatures =====================

CREATE OR REPLACE FUNCTION core.periodic_consent_source(p_consent uuid) RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
BEGIN RAISE EXCEPTION 'Superseded: compose the view from documents'' consent facts (core.periodic_consent_view, P5)' USING ERRCODE='0A000'; END $$;
REVOKE ALL ON FUNCTION core.periodic_consent_source(uuid) FROM PUBLIC,bank_core;
