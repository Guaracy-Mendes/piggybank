-- P5 step 9D, documents' step 4D (ADR 0003): documents' periodic offers, enrollments and preview reviews use their
-- own records and their owners' facts.
--
-- Staging, publishing and reading offers, recording and withdrawing enrollment consents and archiving preview reviews
-- read the ledger's policies, accounts, owners, clock and activations, and controls' person links, role grants, queue
-- memberships and change proposals. Instead:
--  * documents keeps its own projection of the periodic policies its offers render (documents.periodic_policies),
--    recorded from the ledger's answer before each use (documents.record_periodic_policy). Policies never change;
--    existing ones were copied once;
--  * the ledger answers an account's periodic facts (core.periodic_account_facts: product, state, kind, blocks,
--    current owners and its periodic clock), the preview material for an account and policy
--    (core.periodic_disclosure_material_v1) and a consent's activation (core.periodic_consent_activation). The documents
--    service reports them for the transaction (`bank.periodic_account`, `bank.periodic_disclosure`,
--    `bank.periodic_activations`: {"<consent>": receipt | null});
--  * a withdrawal is recorded only after the ledger blocked the consent's activation (9C); the documents service
--    reports that clearance (`bank.withdrawal_clearance`) and the guard trigger requires it;
--  * the person is the one controls linked to the actor for this request; Finance standing and the offer approval are
--    controls' answers reported for the transaction (`bank.finance_people`, `bank.documents_approval`), as for the
--    ledger (9B);
--  * facts reported before a request lock may be stale once it is held: the documents service reports them again and
--    re-checks ownership (preview review, enrollment) or the approval (publication) before committing;
--  * digests use documents' canonical JSON (documents.record_digest, the same algorithm).
--
-- Cross-schema foreign keys from documents' periodic records to the ledger's accounts and policies remain (the rows
-- are immutable); they go with the per-service database split.

-- ===================== the ledger's facts for documents =====================

-- An account's periodic eligibility, current owners and the ledger's periodic clock. productVersionId is null for an
-- account without a product registration.
CREATE FUNCTION core.periodic_account_facts(p_account uuid) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE a core.ledger_accounts;BEGIN
 SELECT * INTO a FROM core.ledger_accounts WHERE id=p_account;
 IF NOT FOUND THEN RAISE EXCEPTION 'Account unavailable' USING ERRCODE='P0002'; END IF;
 RETURN jsonb_build_object('accountId',a.id,'productVersionId',(SELECT product_version_id FROM core.account_registry WHERE id=a.id),
  'state',a.state,'kind',a.kind,'debitBlocked',a.debit_blocked,'creditBlocked',a.credit_blocked,
  'owners',coalesce((SELECT jsonb_agg(person_id ORDER BY person_id) FROM core.account_relationships WHERE account_id=a.id AND kind='OWNER' AND revoked_at IS NULL),'[]'::jsonb),
  'clock',core.utc_text(core.periodic_clock()));
END $$;

-- {"consentId", "activation": core.periodic_activation_receipt | null}.
CREATE FUNCTION core.periodic_consent_activation(p_consent uuid) RETURNS jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE aid uuid;BEGIN
 SELECT id INTO aid FROM core.periodic_activations WHERE consent_id=p_consent;
 RETURN jsonb_build_object('consentId',p_consent,'activation',CASE WHEN aid IS NULL THEN NULL ELSE core.periodic_activation_receipt(aid) END);
END $$;

REVOKE ALL ON FUNCTION core.periodic_account_facts(uuid),core.periodic_consent_activation(uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION core.periodic_account_facts(uuid),core.periodic_consent_activation(uuid) TO bank_core;

-- ===================== documents: projection of periodic policies =====================

CREATE TABLE documents.periodic_policies(
 id uuid PRIMARY KEY,product_version_id uuid NOT NULL,code text NOT NULL,version integer NOT NULL,effective_from date NOT NULL,effective_until date NOT NULL,
 document jsonb NOT NULL,digest text NOT NULL CHECK(digest~'^[0-9a-f]{64}$'),recorded_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE TRIGGER immutable_periodic_policies BEFORE UPDATE OR DELETE OR TRUNCATE ON documents.periodic_policies FOR EACH STATEMENT EXECUTE FUNCTION documents.immutable_record();
REVOKE ALL ON documents.periodic_policies FROM bank_documents;
GRANT SELECT ON documents.periodic_policies TO bank_documents;
INSERT INTO documents.periodic_policies(id,product_version_id,code,version,effective_from,effective_until,document,digest)
SELECT id,product_version_id,code,version,effective_from,effective_until,document,digest FROM core.periodic_policies ON CONFLICT DO NOTHING;

-- p_saved: the ledger's published policy ({"policy": document, "digest", ...}). Idempotent; a policy never changes.
CREATE FUNCTION documents.record_periodic_policy(p_saved jsonb) RETURNS void
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE d jsonb:=p_saved->'policy';BEGIN
 IF jsonb_typeof(d) IS DISTINCT FROM 'object' OR coalesce(p_saved->>'digest','') !~ '^[0-9a-f]{64}$' OR documents.record_digest(d) IS DISTINCT FROM p_saved->>'digest' THEN
  RAISE EXCEPTION 'Invalid periodic policy' USING ERRCODE='22023'; END IF;
 INSERT INTO documents.periodic_policies(id,product_version_id,code,version,effective_from,effective_until,document,digest)
 VALUES((d->>'id')::uuid,(d->>'productVersionId')::uuid,d->>'code',(d->>'version')::integer,(d->>'effectiveFrom')::date,(d->>'effectiveUntil')::date,d,p_saved->>'digest')
 ON CONFLICT DO NOTHING;
 IF NOT EXISTS(SELECT 1 FROM documents.periodic_policies WHERE id=(d->>'id')::uuid AND document=d AND digest=p_saved->>'digest') THEN
  RAISE EXCEPTION 'Periodic policy conflict' USING ERRCODE='23505'; END IF;
END $$;

-- ===================== documents: facts reported for the transaction =====================

-- The ledger's facts for this account (`bank.periodic_account`, core.periodic_account_facts).
CREATE FUNCTION documents.periodic_account_fact(p_account uuid) RETURNS jsonb
LANGUAGE plpgsql STABLE SET search_path=pg_catalog AS $$
DECLARE f jsonb:=nullif(current_setting('bank.periodic_account',true),'')::jsonb;BEGIN
 IF f IS NULL OR jsonb_typeof(f) IS DISTINCT FROM 'object' OR f->>'accountId' IS DISTINCT FROM p_account::text OR jsonb_typeof(f->'owners') IS DISTINCT FROM 'array'
 OR jsonb_typeof(f->'clock') IS DISTINCT FROM 'string' THEN RAISE EXCEPTION 'Current ledger account facts required'; END IF;
 RETURN f;
END $$;

-- Whether the ledger reported p_person as a current owner of p_account.
CREATE FUNCTION documents.periodic_owner(p_account uuid,p_person uuid) RETURNS boolean
LANGUAGE sql STABLE SET search_path=pg_catalog AS
$$ SELECT p_person IS NOT NULL AND documents.periodic_account_fact(p_account)->'owners' ? p_person::text $$;

-- The ledger's preview material for this account and policy (`bank.periodic_disclosure`).
CREATE FUNCTION documents.periodic_disclosure_fact(p_account uuid,p_policy uuid) RETURNS jsonb
LANGUAGE plpgsql STABLE SET search_path=pg_catalog AS $$
DECLARE f jsonb:=nullif(current_setting('bank.periodic_disclosure',true),'')::jsonb;BEGIN
 IF f IS NULL OR jsonb_typeof(f) IS DISTINCT FROM 'object' OR f->>'accountId' IS DISTINCT FROM p_account::text OR f->'policy'->>'id' IS DISTINCT FROM p_policy::text
 OR f->>'source' IS DISTINCT FROM 'CORE_APPROVED_PERIODIC_DISCLOSURE_V1' OR documents.record_digest(f->'policy') IS DISTINCT FROM f->>'policyDigest' THEN
  RAISE EXCEPTION 'Current ledger disclosure required'; END IF;
 RETURN f;
END $$;

-- The ledger's activation receipt for the consent, or NULL when it reported none (`bank.periodic_activations`).
CREATE FUNCTION documents.periodic_activation_fact(p_consent uuid) RETURNS jsonb
LANGUAGE plpgsql STABLE SET search_path=pg_catalog AS $$
DECLARE f jsonb:=nullif(current_setting('bank.periodic_activations',true),'')::jsonb;BEGIN
 IF f IS NULL OR jsonb_typeof(f) IS DISTINCT FROM 'object' OR NOT f ? p_consent::text THEN RAISE EXCEPTION 'Current ledger activation facts required'; END IF;
 RETURN CASE WHEN jsonb_typeof(f->p_consent::text)='object' THEN f->p_consent::text END;
END $$;

-- Whether controls reported, for this transaction, change p_id of kind p_kind as approved and unexpired for exactly
-- this resource, digest, maker and checker (`bank.documents_approval`: {kind, change}).
CREATE FUNCTION documents.approved_change_fact(p_id uuid,p_kind text,p_resource uuid,p_digest text,p_maker uuid,p_checker uuid) RETURNS boolean
LANGUAGE plpgsql STABLE SET search_path=pg_catalog AS $$
DECLARE f jsonb:=nullif(current_setting('bank.documents_approval',true),'')::jsonb;c jsonb;BEGIN
 IF f IS NULL OR jsonb_typeof(f) IS DISTINCT FROM 'object' OR jsonb_typeof(f->'change') IS DISTINCT FROM 'object' THEN RETURN false; END IF;
 c:=f->'change';
 RETURN f->>'kind' IS NOT DISTINCT FROM p_kind AND c->>'id' IS NOT DISTINCT FROM p_id::text AND c->>'resourceId' IS NOT DISTINCT FROM p_resource::text
  AND c->>'digest' IS NOT DISTINCT FROM p_digest AND c->>'makerPerson' IS NOT DISTINCT FROM p_maker::text
  AND c->>'checkerPerson' IS NOT DISTINCT FROM p_checker::text AND c->>'state' IS NOT DISTINCT FROM 'APPROVED'
  AND coalesce((c->>'expiresAt')::timestamptz>clock_timestamp(),false);
END $$;

-- Whether controls reported, for this transaction, a current finance_adjuster (maker) or finance_approver (checker)
-- grant for p_person and, when p_queue, finance-operations queue membership to review or approve (`bank.finance_people`).
CREATE FUNCTION documents.finance_standing(p_person uuid,p_checker boolean,p_queue boolean) RETURNS boolean
LANGUAGE plpgsql STABLE SET search_path=pg_catalog AS $$
DECLARE f jsonb:=nullif(current_setting('bank.finance_people',true),'')::jsonb;s jsonb;BEGIN
 IF p_person IS NULL OR f IS NULL OR jsonb_typeof(f) IS DISTINCT FROM 'object' THEN RETURN false; END IF;
 s:=f->p_person::text;
 IF jsonb_typeof(s) IS DISTINCT FROM 'object' THEN RETURN false; END IF;
 RETURN s->(CASE WHEN p_checker THEN 'approver' ELSE 'adjuster' END)='true'::jsonb
  AND (NOT p_queue OR s->(CASE WHEN p_checker THEN 'approve' ELSE 'review' END)='true'::jsonb);
END $$;

REVOKE ALL ON FUNCTION documents.record_periodic_policy(jsonb),documents.periodic_account_fact(uuid),documents.periodic_owner(uuid,uuid),
 documents.periodic_disclosure_fact(uuid,uuid),documents.periodic_activation_fact(uuid),documents.approved_change_fact(uuid,text,uuid,text,uuid,uuid),
 documents.finance_standing(uuid,boolean,boolean) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION documents.record_periodic_policy(jsonb),documents.periodic_account_fact(uuid),documents.periodic_owner(uuid,uuid),
 documents.periodic_disclosure_fact(uuid,uuid),documents.periodic_activation_fact(uuid),documents.approved_change_fact(uuid,text,uuid,text,uuid,uuid),
 documents.finance_standing(uuid,boolean,boolean) TO bank_documents;

-- ===================== documents' periodic functions =====================

CREATE OR REPLACE FUNCTION documents.require_periodic_finance_person(p_person uuid,p_checker boolean)
 RETURNS void
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'documents'
AS $function$
BEGIN
 IF NOT documents.finance_standing(p_person,p_checker,false) THEN RAISE EXCEPTION 'Current Finance role required'; END IF;
 IF NOT documents.finance_standing(p_person,p_checker,true) THEN RAISE EXCEPTION 'Current Finance queue required'; END IF;
END $function$;

CREATE OR REPLACE FUNCTION documents.require_periodic_actor(p_actor jsonb,p_person uuid,p_staff boolean)
 RETURNS void
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'documents'
AS $function$
BEGIN
 IF p_actor->>'trust' IS DISTINCT FROM (CASE WHEN p_staff THEN 'WORKFORCE' ELSE 'CUSTOMER' END) THEN RAISE EXCEPTION 'Current trust context required'; END IF;
 IF p_person IS NULL THEN RAISE EXCEPTION 'Current canonical identity required'; END IF;
 IF coalesce(length(p_actor->>'clientId'),0) NOT BETWEEN 1 AND 256 THEN RAISE EXCEPTION 'Current client required'; END IF;
 IF p_staff THEN PERFORM documents.require_periodic_finance_person(p_person,false); END IF;
END $function$;

CREATE OR REPLACE FUNCTION documents.periodic_offer_material_v1(p_id uuid,p_policy uuid)
 RETURNS jsonb
 LANGUAGE plpgsql
 STABLE SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'documents'
AS $function$
DECLARE policy documents.periodic_policies; price text; period_text text; title text;
BEGIN
 SELECT * INTO STRICT policy FROM documents.periodic_policies WHERE id=p_policy;
 IF p_id IS NULL OR p_id='00000000-0000-0000-0000-000000000000'::uuid
 OR policy.document->>'id' IS DISTINCT FROM policy.id::text OR policy.document->>'productVersionId' IS DISTINCT FROM policy.product_version_id::text
 OR policy.document->>'activation' IS DISTINCT FROM 'PREVIEW_ONLY' OR policy.document->>'label' IS DISTINCT FROM 'SYNTHETIC'
 OR policy.document->>'code' IS DISTINCT FROM policy.code OR (policy.document->>'version')::integer IS DISTINCT FROM policy.version
 OR (policy.document->>'effectiveFrom')::date IS DISTINCT FROM policy.effective_from OR (policy.document->>'effectiveUntil')::date IS DISTINCT FROM policy.effective_until
 OR policy.document->'calendar'->>'timezone' IS DISTINCT FROM 'UTC'
 OR documents.record_digest(policy.document) IS DISTINCT FROM policy.digest THEN RAISE EXCEPTION 'Original approved calculation reference required'; END IF;
 CASE policy.document->'calculation'->>'kind'
 WHEN 'MONTHLY_FIXED_FEE' THEN
  title:='Synthetic monthly fee enrollment terms';
  price:='The fixed fee for each complete eligible calendar month is '||(policy.document->'calculation'->'amount'->>'minorUnits')||' TST minor units. TST has scale 2. No proration applies.';
  period_text:='The earliest eligible month starts on the first day of the next UTC calendar month after acceptance, or the calculation reference start if later.';
 WHEN 'DAILY_CREDIT_ACCRUAL' THEN
  title:='Synthetic daily credit enrollment terms';
  price:='The annual credit rate is '||(policy.document->'calculation'->>'annualBasisPoints')||' basis points. Nonnegative closing booked TST minor units multiply that rate and divide by 3650000. ACT/365 fixed applies including leap years, with half-up rounding to one minor unit each day. Holds are separate from booked balance.';
  period_text:='The earliest eligible day is the next UTC calendar day after acceptance, or the calculation reference start if later.';
 ELSE RAISE EXCEPTION 'Supported calculation reference required'; END CASE;
 RETURN jsonb_build_object('formatVersion',1,'source','DOCUMENTS_PERIODIC_ENROLLMENT_TERMS_V1','id',p_id,'kind','SYNTHETIC_PERIODIC_ENROLLMENT_OFFER','productVersionId',policy.product_version_id,'policy',policy.document,'policyDigest',policy.digest,'title',title,'text',
 E'SYNTHETIC ENROLLMENT TERMS. TST has no monetary value. These separately approved terms are distinct from preview disclosures and review acknowledgments.\n\n'||price||E'\n\n'||period_text||' Every eligible period must be wholly within '||to_char(policy.effective_from,'YYYY-MM-DD')||' inclusive to '||to_char(policy.effective_until,'YYYY-MM-DD')||E' exclusive. Acceptance never authorizes retroactive periods.\n\nThe complete frozen calculation reference and UTC calendar are part of these terms. Only explicitly declared business weekdays and holidays apply. The due time is the calendar cutoff on the first declared business day on or after the exclusive period end, searching offsets zero through fourteen calendar days.\n\nBy explicitly accepting this exact offer, the sole current account owner requests enrollment and consents to the described synthetic fee or credit only for eligible periods after separate Core activation. The request remains PENDING_ACTIVATION; financial effects require separate approved activation and native due-period execution. No funds are reserved by acceptance. Current account restrictions, ownership, eligibility and authoritative economic finalization must be rechecked before any future financial effect.\n\nYou may withdraw this pending request before activation. Withdrawal prevents its future activation and cannot be undone by replaying acceptance. A new approved offer and explicit acceptance are required for a new enrollment after withdrawal. Different calculation or terms material requires new approval and acceptance. Reading or acknowledging preview information never constitutes acceptance of these terms.');
END $function$;

CREATE OR REPLACE FUNCTION documents.stage_periodic_offer(p_policy uuid,p_key uuid,p_reason text,p_actor jsonb,p_person uuid)
 RETURNS uuid
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'documents'
AS $function$
DECLARE saved documents.periodic_offer_requests;target uuid:=gen_random_uuid();material jsonb;stamp timestamptz;
BEGIN
 IF p_key IS NULL OR p_key='00000000-0000-0000-0000-000000000000'::uuid OR length(p_reason) NOT BETWEEN 4 AND 240 OR p_reason<>btrim(p_reason) OR p_reason~'[[:cntrl:]]' THEN RAISE EXCEPTION 'Exact request key and reason required'; END IF;
 PERFORM pg_advisory_xact_lock(hashtextextended(jsonb_build_array(p_actor->>'issuer',p_actor->>'subject',p_actor->>'clientId',p_key)::text,201));
 PERFORM documents.require_periodic_actor(p_actor,p_person,true);
 SELECT * INTO saved FROM documents.periodic_offer_requests WHERE issuer=p_actor->>'issuer' AND subject=p_actor->>'subject' AND client_id=p_actor->>'clientId' AND request_key=p_key;
 IF FOUND THEN
  IF saved.policy_id IS DISTINCT FROM p_policy OR saved.reason IS DISTINCT FROM p_reason OR saved.maker_person IS DISTINCT FROM p_person THEN RAISE EXCEPTION 'Offer request scope conflict'; END IF;
  RETURN saved.id;
 END IF;
 material:=documents.periodic_offer_material_v1(target,p_policy);stamp:=clock_timestamp();
 INSERT INTO documents.periodic_offer_requests VALUES(target,p_actor->>'issuer',p_actor->>'subject',p_actor->>'clientId',p_key,p_actor,p_person,p_policy,material,documents.record_digest(material),p_reason,stamp,stamp+interval '24 hours');
 RETURN target;
END $function$;

CREATE OR REPLACE FUNCTION documents.published_periodic_offer(p_id uuid)
 RETURNS jsonb
 LANGUAGE plpgsql
 STABLE SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'documents'
AS $function$
DECLARE saved documents.periodic_offers;proof jsonb;
BEGIN
 SELECT * INTO saved FROM documents.periodic_offers WHERE id=p_id;IF NOT FOUND THEN RETURN NULL; END IF;
 proof:=jsonb_build_object('id',saved.id,'digest',saved.digest,'makerPerson',saved.maker_person,'checkerPerson',saved.checker_person,'publishedAt',to_char(saved.published_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'));
 IF saved.material->>'id' IS DISTINCT FROM saved.id::text OR saved.material->>'productVersionId' IS DISTINCT FROM saved.product_version_id::text OR saved.material->'policy'->>'id' IS DISTINCT FROM saved.policy_id::text
 OR documents.record_digest(saved.material) IS DISTINCT FROM saved.digest
 OR documents.record_digest(saved.material->'policy') IS DISTINCT FROM saved.material->>'policyDigest'
 OR documents.record_digest(proof) IS DISTINCT FROM saved.publication_digest THEN RAISE EXCEPTION 'Published offer integrity conflict'; END IF;
 RETURN jsonb_build_object('material',saved.material,'digest',saved.digest,'publishedAt',proof->>'publishedAt','publicationDigest',saved.publication_digest);
END $function$;

CREATE OR REPLACE FUNCTION documents.publish_periodic_offer(p_id uuid,p_actor jsonb,p_person uuid)
 RETURNS uuid
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'documents'
AS $function$
DECLARE request documents.periodic_offer_requests;approval jsonb;checker uuid;stamp timestamptz;proof jsonb;material jsonb;
BEGIN
 SELECT * INTO STRICT request FROM documents.periodic_offer_requests WHERE id=p_id;
 PERFORM pg_advisory_xact_lock(hashtextextended(request.policy_id::text,202));
 PERFORM documents.require_periodic_actor(p_actor,p_person,true);
 IF request.maker_person IS DISTINCT FROM p_person THEN RAISE EXCEPTION 'Original canonical maker required'; END IF;
 IF EXISTS(SELECT 1 FROM documents.periodic_offers WHERE id=p_id) THEN PERFORM documents.published_periodic_offer(p_id);RETURN p_id; END IF;
 approval:=nullif(current_setting('bank.documents_approval',true),'')::jsonb->'change';checker:=(approval->>'checkerPerson')::uuid;
 IF checker IS NULL OR checker=request.maker_person OR NOT documents.approved_change_fact(p_id,'PERIODIC_OFFER',p_id,request.digest,request.maker_person,checker) OR request.expires_at<=clock_timestamp() THEN RAISE EXCEPTION 'Exact independent unexpired offer approval required'; END IF;
 PERFORM documents.require_periodic_finance_person(checker,true);
 material:=documents.periodic_offer_material_v1(p_id,request.policy_id);
 IF material IS DISTINCT FROM request.material OR documents.record_digest(material) IS DISTINCT FROM request.digest
 OR (material->'policy'->>'effectiveUntil')::date<=(clock_timestamp() AT TIME ZONE 'UTC')::date THEN RAISE EXCEPTION 'Original unexpired offer material required'; END IF;
 stamp:=clock_timestamp();IF (approval->>'expiresAt')::timestamptz<=stamp OR request.expires_at<=stamp THEN RAISE EXCEPTION 'Offer approval expired during publication'; END IF;
 proof:=jsonb_build_object('id',p_id,'digest',request.digest,'makerPerson',request.maker_person,'checkerPerson',checker,'publishedAt',to_char(stamp AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'));
 INSERT INTO documents.periodic_offers VALUES(p_id,request.policy_id,(material->>'productVersionId')::uuid,material,request.digest,request.maker_person,checker,stamp,documents.record_digest(proof));
 RETURN p_id;
END $function$;

CREATE OR REPLACE FUNCTION documents.periodic_preview_review(p_account uuid,p_policy uuid,p_person uuid)
 RETURNS jsonb
 LANGUAGE plpgsql
 STABLE SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'documents'
AS $function$
DECLARE saved documents.periodic_preview_reviews; doc jsonb; material jsonb;
BEGIN
 SELECT * INTO saved FROM documents.periodic_preview_reviews WHERE account_id=p_account AND policy_id=p_policy AND person_id=p_person;
 IF NOT FOUND THEN RETURN NULL; END IF;
 doc:=saved.document;material:=doc->'material';
 IF documents.record_digest(doc) IS DISTINCT FROM saved.digest
 OR documents.record_digest(material) IS DISTINCT FROM saved.material_digest
 OR documents.record_digest(material->'policy') IS DISTINCT FROM material->>'policyDigest'
 OR doc->>'id' IS DISTINCT FROM saved.id::text OR doc->>'accountId' IS DISTINCT FROM saved.account_id::text OR doc->>'policyId' IS DISTINCT FROM saved.policy_id::text
 OR material->>'accountId' IS DISTINCT FROM saved.account_id::text OR material->'policy'->>'id' IS DISTINCT FROM saved.policy_id::text
 OR doc->>'materialDigest' IS DISTINCT FROM saved.material_digest OR (doc->>'reviewedAt')::timestamptz IS DISTINCT FROM saved.reviewed_at
 OR doc->>'attributionDigest' IS DISTINCT FROM documents.record_digest(jsonb_build_object('id',saved.id,'actor',saved.actor_context,'personId',saved.person_id))
 OR doc->>'kind' IS DISTINCT FROM 'PREVIEW_REVIEW_ONLY' OR doc->>'source' IS DISTINCT FROM 'DOCUMENTS_PERIODIC_PREVIEW_REVIEW_V1'
 OR (doc->>'formatVersion')::integer IS DISTINCT FROM 1
 OR doc->>'statement' IS DISTINCT FROM 'I acknowledge reviewing this exact synthetic preview disclosure. This does not enroll my account, accept financial terms, authorize a charge or interest credit, or activate a policy.'
 THEN RAISE EXCEPTION 'Retained preview review integrity conflict'; END IF;
 RETURN jsonb_build_object('review',doc,'digest',saved.digest);
END $function$;

CREATE OR REPLACE FUNCTION documents.acknowledge_periodic_preview(p_account uuid,p_policy uuid,p_key uuid,p_actor jsonb,p_person uuid,p_digest text,p_acknowledged boolean)
 RETURNS uuid
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'documents'
AS $function$
DECLARE prior documents.periodic_review_requests; saved documents.periodic_preview_reviews; material jsonb; doc jsonb; event jsonb;
 target uuid:=gen_random_uuid();stamp timestamptz;stamp_text text;expected text;
BEGIN
 IF p_key IS NULL OR p_key='00000000-0000-0000-0000-000000000000'::uuid OR p_digest IS NULL OR p_digest!~'^[0-9a-f]{64}$'
 OR p_acknowledged IS DISTINCT FROM true OR p_actor->>'trust' IS DISTINCT FROM 'CUSTOMER'
 OR coalesce(length(p_actor->>'issuer'),0) NOT BETWEEN 1 AND 2048 OR coalesce(length(p_actor->>'subject'),0) NOT BETWEEN 1 AND 512 OR coalesce(length(p_actor->>'clientId'),0) NOT BETWEEN 1 AND 256
 THEN RAISE EXCEPTION 'Explicit customer preview review and exact material digest required'; END IF;
 PERFORM pg_advisory_xact_lock(hashtextextended(jsonb_build_array(p_actor->>'issuer',p_actor->>'subject',p_actor->>'clientId',p_key)::text,193));
 PERFORM pg_advisory_xact_lock(hashtextextended(jsonb_build_array(p_person,p_account,p_policy)::text,194));
 IF p_person IS NULL THEN RAISE EXCEPTION 'Current canonical customer identity required'; END IF;
 IF NOT documents.periodic_owner(p_account,p_person) THEN RAISE EXCEPTION 'Current native owner required'; END IF;
 SELECT * INTO prior FROM documents.periodic_review_requests WHERE issuer=p_actor->>'issuer' AND subject=p_actor->>'subject' AND client_id=p_actor->>'clientId' AND request_key=p_key;
 IF FOUND THEN
  IF prior.account_id IS DISTINCT FROM p_account OR prior.policy_id IS DISTINCT FROM p_policy OR prior.person_id IS DISTINCT FROM p_person OR prior.expected_digest IS DISTINCT FROM p_digest THEN RAISE EXCEPTION 'Preview review request scope conflict'; END IF;
  doc:=documents.periodic_preview_review(p_account,p_policy,p_person);
  IF doc->'review'->>'id' IS DISTINCT FROM prior.review_id::text OR doc->'review'->>'materialDigest' IS DISTINCT FROM p_digest THEN RAISE EXCEPTION 'Original preview review link required'; END IF;
  RETURN prior.review_id;
 END IF;
 SELECT * INTO saved FROM documents.periodic_preview_reviews WHERE person_id=p_person AND account_id=p_account AND policy_id=p_policy;
 IF FOUND THEN
  IF saved.material_digest IS DISTINCT FROM p_digest THEN RAISE EXCEPTION 'Original reviewed material required'; END IF;
  PERFORM documents.periodic_preview_review(p_account,p_policy,p_person);
  target:=saved.id;
 ELSE
  material:=documents.periodic_disclosure_fact(p_account,p_policy);
  expected:=documents.record_digest(material);
  IF expected IS DISTINCT FROM p_digest THEN RAISE EXCEPTION 'Displayed material changed or digest does not match'; END IF;
  stamp:=clock_timestamp();stamp_text:=to_char(stamp AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"');
  doc:=jsonb_build_object('formatVersion',1,'source','DOCUMENTS_PERIODIC_PREVIEW_REVIEW_V1','kind','PREVIEW_REVIEW_ONLY','id',target,'accountId',p_account,'policyId',p_policy,'material',material,'materialDigest',expected,'reviewedAt',stamp_text,'attributionDigest',documents.record_digest(jsonb_build_object('id',target,'actor',p_actor,'personId',p_person)),'statement','I acknowledge reviewing this exact synthetic preview disclosure. This does not enroll my account, accept financial terms, authorize a charge or interest credit, or activate a policy.');
  INSERT INTO documents.periodic_preview_reviews(id,person_id,account_id,policy_id,actor_context,material_digest,document,digest,reviewed_at)
  VALUES(target,p_person,p_account,p_policy,p_actor,expected,doc,documents.record_digest(doc),stamp);
  event:=jsonb_build_object('eventId',target,'eventType','periodic.preview.reviewed','schemaVersion',1,'producer','documents','aggregateId',target,'aggregateVersion',1,'occurredAt',stamp_text,'correlationId',p_key,'causationId',p_key::text,'data',jsonb_build_object('reviewId',target,'accountId',p_account,'policyId',p_policy,'materialDigest',expected,'kind','PREVIEW_REVIEW_ONLY'));
  INSERT INTO documents.outbox(event_id,aggregate_id,aggregate_version,document,fingerprint) VALUES(target,target,1,event,documents.record_digest(event));
 END IF;
 INSERT INTO documents.periodic_review_requests(issuer,subject,client_id,request_key,person_id,account_id,policy_id,expected_digest,review_id)
 VALUES(p_actor->>'issuer',p_actor->>'subject',p_actor->>'clientId',p_key,p_person,p_account,p_policy,p_digest,target);
 RETURN target;
END $function$;

CREATE OR REPLACE FUNCTION documents.periodic_enrollment(p_account uuid,p_offer uuid,p_person uuid)
 RETURNS jsonb
 LANGUAGE plpgsql
 STABLE SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'documents'
AS $function$
DECLARE c documents.periodic_enrollment_consents;w documents.periodic_enrollment_withdrawals;material jsonb;activation jsonb;stopped boolean;
BEGIN
 SELECT * INTO c FROM documents.periodic_enrollment_consents WHERE account_id=p_account AND offer_id=p_offer AND person_id=p_person;IF NOT FOUND THEN RETURN NULL; END IF;
 material:=c.document->'offer'->'material';
 IF documents.record_digest(c.document) IS DISTINCT FROM c.digest
 OR c.document->>'id' IS DISTINCT FROM c.id::text OR c.document->>'accountId' IS DISTINCT FROM c.account_id::text OR c.document->'offer'->'material'->>'id' IS DISTINCT FROM c.offer_id::text
 OR (c.document->>'acceptedAt')::timestamptz IS DISTINCT FROM c.accepted_at OR c.document->>'kind' IS DISTINCT FROM 'PERIODIC_ENROLLMENT_CONSENT'
 OR c.document->>'attributionDigest' IS DISTINCT FROM documents.record_digest(jsonb_build_object('id',c.id,'personId',c.person_id,'actor',c.actor_context))
 OR documents.record_digest(material) IS DISTINCT FROM c.document->'offer'->>'digest'
 OR documents.record_digest(material->'policy') IS DISTINCT FROM material->>'policyDigest'
 THEN RAISE EXCEPTION 'Consent integrity conflict'; END IF;
 SELECT * INTO w FROM documents.periodic_enrollment_withdrawals WHERE consent_id=c.id;
 IF FOUND THEN
  IF documents.record_digest(w.document) IS DISTINCT FROM w.digest
  OR w.document->>'id' IS DISTINCT FROM w.id::text OR w.document->>'consentId' IS DISTINCT FROM c.id::text OR w.document->>'consentDigest' IS DISTINCT FROM c.digest OR (w.document->>'withdrawnAt')::timestamptz IS DISTINCT FROM w.withdrawn_at OR w.person_id IS DISTINCT FROM c.person_id
  OR w.document->>'attributionDigest' IS DISTINCT FROM documents.record_digest(jsonb_build_object('id',w.id,'personId',w.person_id,'actor',w.actor_context)) THEN RAISE EXCEPTION 'Withdrawal integrity conflict'; END IF;
 END IF;
 activation:=documents.periodic_activation_fact(c.id);
 IF activation IS NOT NULL THEN
  IF w.id IS NOT NULL THEN RAISE EXCEPTION 'Activated consent cannot have a pending withdrawal';END IF;
  IF activation->'activation'->>'consentId' IS DISTINCT FROM c.id::text OR activation->'activation'->>'consentDigest' IS DISTINCT FROM c.digest OR documents.record_digest(activation->'activation') IS DISTINCT FROM activation->>'digest' THEN RAISE EXCEPTION 'Activation scope conflict';END IF;
  stopped:=(activation->>'stopped')::boolean;
 END IF;
 RETURN jsonb_build_object('consent',c.document,'consentDigest',c.digest,'withdrawal',w.document,'withdrawalDigest',w.digest,'activation',activation,'status',CASE WHEN w.id IS NOT NULL THEN 'WITHDRAWN' WHEN activation IS NULL THEN 'PENDING_ACTIVATION' WHEN stopped THEN 'PAUSED' ELSE 'ACTIVE' END,'financialActivation',CASE WHEN activation IS NULL THEN 'DISABLED' WHEN stopped THEN 'PAUSED' ELSE 'ENABLED' END);
END $function$;

CREATE OR REPLACE FUNCTION documents.request_periodic_enrollment(p_account uuid,p_offer uuid,p_key uuid,p_actor jsonb,p_person uuid,p_action text,p_digest text,p_explicit boolean)
 RETURNS jsonb
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'documents'
AS $function$
DECLARE prior documents.periodic_enrollment_requests;c documents.periodic_enrollment_consents;w documents.periodic_enrollment_withdrawals;a jsonb;
 offer jsonb;material jsonb;doc jsonb;event jsonb;stamp timestamptz;stamp_text text;target uuid:=gen_random_uuid();first_period date;period_end date;created boolean:=false;
BEGIN
 IF p_action NOT IN ('ENROLL','WITHDRAW') OR p_action IS NULL OR p_key IS NULL OR p_key='00000000-0000-0000-0000-000000000000'::uuid OR p_digest IS NULL OR p_digest!~'^[0-9a-f]{64}$' OR p_explicit IS DISTINCT FROM true THEN RAISE EXCEPTION 'Explicit exact enrollment command required'; END IF;
 PERFORM pg_advisory_xact_lock(hashtextextended(jsonb_build_array(p_actor->>'issuer',p_actor->>'subject',p_actor->>'clientId',p_key)::text,203));
 PERFORM pg_advisory_xact_lock(hashtextextended(jsonb_build_array(p_account,p_offer)::text,204));
 a:=documents.periodic_account_fact(p_account);
 PERFORM documents.require_periodic_actor(p_actor,p_person,false);
 IF NOT documents.periodic_owner(p_account,p_person) THEN RAISE EXCEPTION 'Current account owner required'; END IF;
 SELECT * INTO prior FROM documents.periodic_enrollment_requests WHERE issuer=p_actor->>'issuer' AND subject=p_actor->>'subject' AND client_id=p_actor->>'clientId' AND request_key=p_key;
 IF FOUND THEN
  IF prior.person_id IS DISTINCT FROM p_person OR prior.account_id IS DISTINCT FROM p_account OR prior.offer_id IS DISTINCT FROM p_offer OR prior.action IS DISTINCT FROM p_action OR prior.expected_digest IS DISTINCT FROM p_digest THEN RAISE EXCEPTION 'Enrollment request scope conflict'; END IF;
  doc:=documents.periodic_enrollment(p_account,p_offer,p_person);
  IF doc->'consent'->>'id' IS DISTINCT FROM prior.consent_id::text OR (p_action='WITHDRAW' AND doc->'withdrawal'->>'id' IS DISTINCT FROM prior.receipt_id::text) THEN RAISE EXCEPTION 'Original enrollment receipt required'; END IF;
  RETURN doc;
 END IF;
 SELECT * INTO c FROM documents.periodic_enrollment_consents WHERE account_id=p_account AND offer_id=p_offer;
 IF FOUND AND c.person_id IS DISTINCT FROM p_person THEN RAISE EXCEPTION 'Another canonical owner already requested enrollment'; END IF;
 IF p_action='ENROLL' THEN
  IF c.id IS NOT NULL THEN
   PERFORM documents.periodic_enrollment(p_account,p_offer,p_person);
   IF c.document->'offer'->>'digest' IS DISTINCT FROM p_digest OR EXISTS(SELECT 1 FROM documents.periodic_enrollment_withdrawals WHERE consent_id=c.id) THEN RAISE EXCEPTION 'Existing withdrawn or different consent cannot be replaced'; END IF;
   target:=c.id;
  ELSE
   IF a->>'productVersionId' IS NULL THEN RAISE EXCEPTION 'Account unavailable' USING ERRCODE='P0002'; END IF;
   offer:=documents.published_periodic_offer(p_offer);IF offer IS NULL THEN RAISE EXCEPTION 'Published offer required'; END IF;material:=offer->'material';
   IF offer->>'digest' IS DISTINCT FROM p_digest OR material->>'productVersionId' IS DISTINCT FROM a->>'productVersionId'
   OR a->>'state' IS DISTINCT FROM 'ACTIVE' OR a->>'kind' IS DISTINCT FROM 'CUSTOMER'
   OR jsonb_array_length(a->'owners')<>1
   OR (material->'policy'->'calculation'->>'kind'='MONTHLY_FIXED_FEE' AND (a->>'debitBlocked')::boolean) OR (material->'policy'->'calculation'->>'kind'='DAILY_CREDIT_ACCRUAL' AND (a->>'creditBlocked')::boolean)
   OR documents.periodic_offer_material_v1(p_offer,(material->'policy'->>'id')::uuid) IS DISTINCT FROM material THEN RAISE EXCEPTION 'Exact current eligible sole-owner offer required'; END IF;
   stamp:=(a->>'clock')::timestamptz;stamp_text:=to_char(stamp AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"');
   IF material->'policy'->'calculation'->>'kind'='MONTHLY_FIXED_FEE' THEN first_period:=greatest((material->'policy'->>'effectiveFrom')::date,(date_trunc('month',stamp AT TIME ZONE 'UTC')+interval '1 month')::date);period_end:=(first_period+interval '1 month')::date;
   ELSE first_period:=greatest((material->'policy'->>'effectiveFrom')::date,(stamp AT TIME ZONE 'UTC')::date+1);period_end:=first_period+1;END IF;
   IF period_end>(material->'policy'->>'effectiveUntil')::date THEN RAISE EXCEPTION USING ERRCODE='P5401',MESSAGE='No complete future eligible period remains'; END IF;
   doc:=jsonb_build_object('formatVersion',1,'source','DOCUMENTS_PERIODIC_ENROLLMENT_CONSENT_V1','kind','PERIODIC_ENROLLMENT_CONSENT','id',target,'accountId',p_account,'offer',offer,'acceptedAt',stamp_text,'earliestPeriodStart',to_char(first_period,'YYYY-MM-DD'),'attributionDigest',documents.record_digest(jsonb_build_object('id',target,'personId',p_person,'actor',p_actor)),'statement','I accept these exact synthetic periodic enrollment terms and request enrollment pending separate Core activation. I understand that acceptance itself does not debit fees or credit interest.');
   INSERT INTO documents.periodic_enrollment_consents VALUES(target,p_account,p_offer,p_person,p_actor,doc,documents.record_digest(doc),stamp);
   SELECT * INTO STRICT c FROM documents.periodic_enrollment_consents WHERE id=target;
   -- A consent recorded by this statement cannot have been activated: the ledger activates only recorded consents.
   PERFORM set_config('bank.periodic_activations',(coalesce(nullif(current_setting('bank.periodic_activations',true),'')::jsonb,'{}'::jsonb)||jsonb_build_object(target::text,NULL))::text,true);
   created:=true;
  END IF;
 ELSE
  IF c.id IS NULL OR c.digest IS DISTINCT FROM p_digest THEN RAISE EXCEPTION 'Original pending consent required for withdrawal'; END IF;
  PERFORM documents.periodic_enrollment(p_account,p_offer,p_person);
  SELECT * INTO w FROM documents.periodic_enrollment_withdrawals WHERE consent_id=c.id;
  IF FOUND THEN target:=w.id;
  ELSE
   stamp:=clock_timestamp();stamp_text:=to_char(stamp AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"');
   doc:=jsonb_build_object('formatVersion',1,'source','DOCUMENTS_PERIODIC_ENROLLMENT_WITHDRAWAL_V1','kind','PERIODIC_ENROLLMENT_WITHDRAWN','id',target,'consentId',c.id,'consentDigest',c.digest,'withdrawnAt',stamp_text,'attributionDigest',documents.record_digest(jsonb_build_object('id',target,'personId',p_person,'actor',p_actor)));
   INSERT INTO documents.periodic_enrollment_withdrawals VALUES(target,c.id,p_person,p_actor,doc,documents.record_digest(doc),stamp);
   created:=true;
  END IF;
 END IF;
 -- Redacted events share consent aggregate identity, with withdrawal version 2.
 IF created THEN
  event:=jsonb_build_object('eventId',target,'eventType',CASE WHEN p_action='ENROLL' THEN 'periodic.enrollment.requested' ELSE 'periodic.enrollment.withdrawn' END,'schemaVersion',1,'producer','documents','aggregateId',c.id,'aggregateVersion',CASE WHEN p_action='ENROLL' THEN 1 ELSE 2 END,'occurredAt',CASE WHEN p_action='ENROLL' THEN c.document->>'acceptedAt' ELSE doc->>'withdrawnAt' END,'correlationId',p_key,'causationId',p_key::text,'data',jsonb_build_object('consentId',c.id,'accountId',p_account,'offerId',p_offer,'status',CASE WHEN p_action='ENROLL' THEN 'PENDING_ACTIVATION' ELSE 'WITHDRAWN' END));
  INSERT INTO documents.outbox(event_id,aggregate_id,aggregate_version,document,fingerprint) VALUES(target,c.id,CASE WHEN p_action='ENROLL' THEN 1 ELSE 2 END,event,documents.record_digest(event));
 END IF;
 INSERT INTO documents.periodic_enrollment_requests VALUES(p_actor->>'issuer',p_actor->>'subject',p_actor->>'clientId',p_key,p_person,p_account,p_offer,p_action,p_digest,c.id,target);
 RETURN documents.periodic_enrollment(p_account,p_offer,p_person);
END $function$;

CREATE OR REPLACE FUNCTION documents.guard_activated_withdrawal()
 RETURNS trigger
 LANGUAGE plpgsql
 SECURITY DEFINER
 SET search_path TO 'pg_catalog', 'documents'
AS $function$ BEGIN
 IF current_setting('bank.withdrawal_clearance',true) IS DISTINCT FROM NEW.consent_id::text THEN RAISE EXCEPTION 'Active enrollment requires Finance suspension; pending withdrawal is unavailable';END IF;RETURN NEW;END $function$;
