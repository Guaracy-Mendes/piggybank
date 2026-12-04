-- P5 step 9B (ADR 0003): the ledger's Finance bookings re-check approvals from their owners' facts.
--
-- Publishing a periodic policy, capturing a basis, executing a Finance correction, reversing a periodic batch and
-- booking a liquidity action re-checked controls' change proposals, role grants, queue memberships and person links,
-- and finance's liquidity approval and policy limits, in those owners' tables. Instead, for the transaction:
--  * the ledger service asks controls for the change record (`GET /internal/v1/controls/changes/{id}?kind=`, or in
--    process) and reports it in `bank.ledger_approval` ({kind, change}); core.approved_change_fact requires the exact
--    id, kind, resource, digest (where bound), maker and checker, state APPROVED and an unexpired record;
--  * it asks controls for each person's Finance standing (`GET /internal/v1/controls/people/{id}/finance-standing`)
--    and reports it in `bank.finance_people`; core.finance_standing reads the role and, where required, the queue;
--  * a basis capture checks the staff link in core's projection (core.identity_people), recorded from controls'
--    answer first, as the consumer workspace does (9A);
--  * finance presents its approval of a liquidity action with the booking (finance.liquidity_action_command now
--    returns it): the details, digest, amount, maker, checker, outcome, decision time and the policy's limits
--    (`bank.liquidity_approval`). The ledger checks it as it checked finance's tables, and keeps its own daily total;
--  * core.minor_text is core's copy of finance's amount check; the liquidity digest uses core's canonical JSON (the
--    same algorithm as finance's, so digests are unchanged).

CREATE FUNCTION core.minor_text(p jsonb) RETURNS boolean LANGUAGE sql IMMUTABLE SET search_path=pg_catalog AS $$
 SELECT jsonb_typeof(p)='string' AND p#>>'{}' ~ '^(0|[1-9][0-9]{0,15})$' $$;

-- Whether controls reported, for this transaction, change p_id of kind p_kind as approved and unexpired for exactly
-- this resource, maker and checker, binding p_digest when one is given.
CREATE FUNCTION core.approved_change_fact(p_id uuid,p_kind text,p_resource uuid,p_digest text,p_maker uuid,p_checker uuid) RETURNS boolean
LANGUAGE plpgsql STABLE SET search_path=pg_catalog AS $$
DECLARE f jsonb:=nullif(current_setting('bank.ledger_approval',true),'')::jsonb;c jsonb;BEGIN
 IF f IS NULL OR jsonb_typeof(f) IS DISTINCT FROM 'object' OR jsonb_typeof(f->'change') IS DISTINCT FROM 'object' THEN RETURN false; END IF;
 c:=f->'change';
 RETURN f->>'kind' IS NOT DISTINCT FROM p_kind AND c->>'id' IS NOT DISTINCT FROM p_id::text AND c->>'resourceId' IS NOT DISTINCT FROM p_resource::text
  AND (p_digest IS NULL OR c->>'digest' IS NOT DISTINCT FROM p_digest) AND c->>'makerPerson' IS NOT DISTINCT FROM p_maker::text
  AND c->>'checkerPerson' IS NOT DISTINCT FROM p_checker::text AND c->>'state' IS NOT DISTINCT FROM 'APPROVED'
  AND coalesce((c->>'expiresAt')::timestamptz>clock_timestamp(),false);
END $$;

-- Whether controls reported, for this transaction, a current finance_adjuster (maker) or finance_approver (checker)
-- grant for p_person and, when p_queue, finance-operations queue membership to review (maker) or approve (checker).
CREATE FUNCTION core.finance_standing(p_person uuid,p_checker boolean,p_queue boolean) RETURNS boolean
LANGUAGE plpgsql STABLE SET search_path=pg_catalog AS $$
DECLARE f jsonb:=nullif(current_setting('bank.finance_people',true),'')::jsonb;s jsonb;BEGIN
 IF p_person IS NULL OR f IS NULL OR jsonb_typeof(f) IS DISTINCT FROM 'object' THEN RETURN false; END IF;
 s:=f->p_person::text;
 IF jsonb_typeof(s) IS DISTINCT FROM 'object' THEN RETURN false; END IF;
 RETURN s->(CASE WHEN p_checker THEN 'approver' ELSE 'adjuster' END)='true'::jsonb
  AND (NOT p_queue OR s->(CASE WHEN p_checker THEN 'approve' ELSE 'review' END)='true'::jsonb);
END $$;

CREATE OR REPLACE FUNCTION core.publish_periodic_policy(p_document jsonb,p_digest text,p_approval uuid,p_maker uuid,p_checker uuid) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE original core.periodic_policies; prior core.periodic_policies; product core.product_versions;
 policy_id uuid:=(p_document->>'id')::uuid; product_id uuid:=(p_document->>'productVersionId')::uuid;
 code_value text:=p_document->>'code'; version_value integer:=(p_document->>'version')::integer;
 from_value date:=(p_document->>'effectiveFrom')::date; until_value date:=(p_document->>'effectiveUntil')::date;
BEGIN
 PERFORM pg_advisory_xact_lock(hashtextextended(product_id::text||'/'||code_value,176));
 SELECT * INTO original FROM core.periodic_policies WHERE id=policy_id;
 IF FOUND THEN
  IF original.document<>p_document OR original.digest<>p_digest OR original.approval_id<>p_approval OR original.maker_person<>p_maker OR original.checker_person<>p_checker THEN RAISE EXCEPTION 'Periodic policy identity conflict'; END IF;
  RETURN false;
 END IF;
 IF encode(sha256(convert_to(core.periodic_policy_canonical(p_document),'UTF8')),'hex')<>p_digest THEN RAISE EXCEPTION 'Periodic policy digest mismatch'; END IF;
 IF NOT core.approved_change_fact(p_approval,'PERIODIC_POLICY',policy_id,p_digest,p_maker,p_checker) THEN RAISE EXCEPTION 'Exact approved periodic policy required'; END IF;
 IF p_maker=p_checker OR NOT core.finance_standing(p_maker,false,true) OR NOT core.finance_standing(p_checker,true,true) THEN RAISE EXCEPTION 'Current independent Finance role and queue required'; END IF;
 SELECT * INTO STRICT product FROM core.product_versions WHERE id=product_id;
 IF from_value<product.effective_from OR until_value>product.effective_until THEN RAISE EXCEPTION 'Periodic policy outside product validity'; END IF;
 SELECT * INTO prior FROM core.periodic_policies WHERE product_version_id=product_id AND code=code_value ORDER BY version DESC LIMIT 1;
 IF FOUND THEN
  IF version_value<>prior.version+1 OR from_value<prior.effective_until OR from_value<(clock_timestamp() AT TIME ZONE 'UTC')::date OR (prior.document->'calculation'->>'kind') IS DISTINCT FROM (p_document->'calculation'->>'kind') THEN RAISE EXCEPTION 'Sequential future nonoverlapping periodic version required'; END IF;
 ELSE
  IF version_value<>1 THEN RAISE EXCEPTION 'First periodic version must be one'; END IF;
 END IF;
 INSERT INTO core.periodic_policies(id,product_version_id,code,version,effective_from,effective_until,document,digest,approval_id,maker_person,checker_person)
 VALUES(policy_id,product_id,code_value,version_value,from_value,until_value,p_document,p_digest,p_approval,p_maker,p_checker);
 RETURN true;
END $$;

CREATE OR REPLACE FUNCTION core.capture_periodic_basis(p_policy uuid,p_account uuid,p_start date,p_key uuid,p_actor jsonb,p_person uuid)
RETURNS uuid LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE saved core.periodic_bases; policy core.periodic_policies; finish date; due timestamptz; candidate date;
 target uuid:=gen_random_uuid(); doc jsonb; count_value integer;
BEGIN
 PERFORM pg_advisory_xact_lock(hashtextextended(jsonb_build_array(p_actor->>'issuer',p_actor->>'subject',p_actor->>'clientId',p_key)::text,179));
 IF p_actor->>'trust' IS DISTINCT FROM 'WORKFORCE' OR p_key IS NULL OR p_key='00000000-0000-0000-0000-000000000000'::uuid
 OR NOT EXISTS(SELECT 1 FROM core.identity_people WHERE issuer=p_actor->>'issuer' AND subject=p_actor->>'subject' AND person_id=p_person)
 OR NOT core.finance_standing(p_person,false,true) THEN RAISE EXCEPTION 'Current canonical Finance capture authority required'; END IF;
 SELECT * INTO saved FROM core.periodic_bases WHERE issuer=p_actor->>'issuer' AND subject=p_actor->>'subject' AND client_id=p_actor->>'clientId' AND request_key=p_key;
 IF FOUND THEN
  IF saved.policy_id IS DISTINCT FROM p_policy OR saved.account_id IS DISTINCT FROM p_account OR saved.period_start IS DISTINCT FROM p_start OR saved.person_id IS DISTINCT FROM p_person THEN RAISE EXCEPTION 'Native basis request scope conflict'; END IF;
  RETURN saved.id;
 END IF;
 SELECT * INTO STRICT policy FROM core.periodic_policies WHERE id=p_policy;
 IF policy.document->>'activation' IS DISTINCT FROM 'PREVIEW_ONLY' OR policy.document->'calendar'->>'timezone' IS DISTINCT FROM 'UTC' OR p_start IS NULL OR p_start>(clock_timestamp() AT TIME ZONE 'UTC')::date THEN RAISE EXCEPTION 'Observed synthetic UTC policy period required'; END IF;
 CASE policy.document->'calculation'->>'kind'
 WHEN 'DAILY_CREDIT_ACCRUAL' THEN finish:=p_start+1;
 WHEN 'MONTHLY_FIXED_FEE' THEN
  IF extract(day FROM p_start)<>1 THEN RAISE EXCEPTION 'Whole calendar month required'; END IF;
  finish:=(p_start+interval '1 month')::date;
 ELSE RAISE EXCEPTION 'Unsupported native basis policy';
 END CASE;
 IF p_start<policy.effective_from OR finish>policy.effective_until THEN RAISE EXCEPTION 'Basis period outside exact policy'; END IF;
 SELECT d::date INTO candidate FROM generate_series(finish::timestamp,finish::timestamp+interval '14 days',interval '1 day') d
 WHERE d::date>=(policy.document->'calendar'->>'coverageFrom')::date AND d::date<(policy.document->'calendar'->>'coverageUntil')::date
 AND extract(isodow FROM d)::integer IN(SELECT value::integer FROM jsonb_array_elements_text(policy.document->'calendar'->'businessWeekdays'))
 AND NOT (policy.document->'calendar'->'holidays' ? to_char(d::date,'YYYY-MM-DD')) ORDER BY d LIMIT 1;
 IF candidate IS NULL THEN RAISE EXCEPTION 'Covered native basis due date required'; END IF;
 due:=(candidate+(policy.document->'calendar'->>'cutoff')::time) AT TIME ZONE 'UTC';
 -- This single statement pins one MVCC source view for account metadata and ALL selected facts.
 WITH scope AS MATERIALIZED(
  SELECT r.product_version_id,r.created_at registered_at,a.state,a.debit_blocked,a.credit_blocked,a.booked,a.held,clock_timestamp() as_of
  FROM core.account_registry r JOIN core.ledger_accounts a ON a.id=r.id
  WHERE r.id=p_account AND r.product_version_id=policy.product_version_id AND a.kind='CUSTOMER'
 ), facts AS MATERIALIZED(
  SELECT j.*,e.delta FROM core.journal_entries e JOIN core.journal_batches j ON j.id=e.batch_id
  WHERE e.account_id=p_account AND j.business_date<finish ORDER BY j.business_date,j.created_at,j.id LIMIT 1001
 ), rows AS(
  SELECT jsonb_build_object('ordinal',row_number() OVER(ORDER BY business_date,created_at,id),'batchId',id,'operationId',operation_id,'postingKind',posting_kind,'businessDate',business_date,'originalBatchId',original_batch,'postedAt',to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),'deltaMinor',delta::text,'journalFingerprint',fingerprint) item,* FROM facts
 ), totals AS(
  SELECT count(*) n,coalesce(sum(delta::numeric) FILTER(WHERE business_date<p_start),0)::text opening,
  coalesce(sum(delta::numeric) FILTER(WHERE business_date>=p_start),0)::text change,
  coalesce(sum(delta::numeric),0)::text closing,coalesce(jsonb_agg(item ORDER BY business_date,created_at,id),'[]'::jsonb) items FROM rows
 )
 SELECT jsonb_build_object('formatVersion',1,'source','CORE_BUSINESS_DATE_BASIS_V1','activation','PREVIEW_ONLY','currency',jsonb_build_object('code','TST','scale',2),'id',target,'policy',policy.document,'policyDigest',policy.digest,
 'accountId',p_account,'productVersionId',s.product_version_id,'periodStart',p_start,'periodEnd',finish,'dueAt',to_char(due AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),
 'coreAsOf',to_char(s.as_of AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),'capturedPersonId',p_person,'accountRegisteredAt',to_char(s.registered_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),
 'accountState',s.state,'debitBlocked',s.debit_blocked,'creditBlocked',s.credit_blocked,'currentBooked',s.booked::text,'currentHeld',s.held::text,'currentAvailable',(s.booked::numeric-s.held::numeric)::text,
 'periodStatus',CASE WHEN finish<=(s.as_of AT TIME ZONE 'UTC')::date THEN 'CLOSED_PERIOD_OBSERVATION' ELSE 'OPEN_PERIOD_PROVISIONAL' END,
 'openingBooked',t.opening,'periodChange',t.change,'observedClosingBooked',t.closing,'sourceCount',t.n,'sourceDigest',encode(sha256(convert_to(core.periodic_policy_canonical(t.items),'UTF8')),'hex'),'items',t.items)
 INTO doc FROM scope s CROSS JOIN totals t;
 IF doc IS NULL THEN RAISE EXCEPTION 'Exact account/product policy binding required'; END IF;
 count_value:=(doc->>'sourceCount')::integer;
 IF count_value>1000 THEN RAISE EXCEPTION USING ERRCODE='P5101',MESSAGE='Native basis source limit exceeded'; END IF;
 INSERT INTO core.periodic_bases(id,issuer,subject,client_id,request_key,actor_context,person_id,policy_id,account_id,period_start,document,digest,captured_at)
 VALUES(target,p_actor->>'issuer',p_actor->>'subject',p_actor->>'clientId',p_key,p_actor,p_person,p_policy,p_account,p_start,doc,encode(sha256(convert_to(core.periodic_policy_canonical(doc),'UTF8')),'hex'),(doc->>'coreAsOf')::timestamptz);
 RETURN target;
END $$;

CREATE OR REPLACE FUNCTION core.execute_finance_correction(p_details jsonb,p_digest text,p_approval uuid,p_maker uuid,p_checker uuid)
RETURNS TABLE(batch_id uuid,created boolean) LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE execution uuid:=(p_details->>'executionId')::uuid; original uuid:=(p_details->>'originalBatchId')::uuid;
 source core.journal_batches; saved core.finance_correction_receipts; legs jsonb; target uuid; made boolean;
BEGIN
 PERFORM pg_advisory_xact_lock(hashtextextended(original::text,1));
 IF NOT core.finance_standing(p_maker,false,true) THEN RAISE EXCEPTION 'Current Finance maker required'; END IF;
 SELECT * INTO saved FROM core.finance_correction_receipts WHERE execution_id=execution;
 IF FOUND THEN
  IF saved.details<>p_details OR saved.details_digest<>p_digest OR saved.approval_id<>p_approval OR saved.maker_person<>p_maker OR saved.checker_person<>p_checker THEN RAISE EXCEPTION 'Correction receipt identity conflict'; END IF;
  RETURN QUERY SELECT saved.batch_id,false;RETURN;
 END IF;
 IF EXISTS(SELECT 1 FROM core.journal_batches WHERE original_batch=original AND posting_kind='CORRECTION') THEN RAISE EXCEPTION 'Source already corrected'; END IF;
 SELECT * INTO STRICT source FROM core.journal_batches WHERE id=original;
 IF source.posting_kind NOT IN ('SYNTHETIC_FUNDING','PERIODIC_FEE','PERIODIC_ACCRUAL') OR source.original_batch IS NOT NULL OR source.operation_id IS DISTINCT FROM (p_details->>'sourceOperationId')::uuid OR source.business_date IS DISTINCT FROM (p_details->>'sourceBusinessDate')::date OR source.fingerprint IS DISTINCT FROM p_details->>'sourceFingerprint' THEN RAISE EXCEPTION 'Exact synthetic funding source required'; END IF;
 IF source.posting_kind IN ('PERIODIC_FEE','PERIODIC_ACCRUAL') THEN IF NOT EXISTS(SELECT 1 FROM core.periodic_postings WHERE core.periodic_postings.batch_id=original) THEN RAISE EXCEPTION 'Native periodic posting receipt required';END IF;PERFORM core.periodic_period_receipt((SELECT finalization_id FROM core.periodic_postings WHERE core.periodic_postings.batch_id=original));END IF;
 PERFORM 1 FROM core.ledger_accounts a WHERE id IN(SELECT account_id FROM core.journal_entries WHERE core.journal_entries.batch_id=original) ORDER BY id FOR UPDATE;
 SELECT jsonb_agg(jsonb_build_object('accountId',e.account_id,'accountKind',a.kind,'originalMinor',e.delta::text,'reversingMinor',(-e.delta::numeric)::text) ORDER BY e.account_id) INTO legs FROM core.journal_entries e JOIN core.ledger_accounts a ON a.id=e.account_id WHERE e.batch_id=original;
 IF jsonb_array_length(legs) IS DISTINCT FROM 2 OR legs IS DISTINCT FROM p_details->'legs' OR (SELECT count(*) FROM core.journal_entries e JOIN core.ledger_accounts a ON a.id=e.account_id WHERE e.batch_id=original AND a.kind='CUSTOMER' AND (CASE WHEN source.posting_kind='PERIODIC_FEE' THEN e.delta<0 ELSE e.delta>0 END))<>1 OR (SELECT count(*) FROM core.journal_entries e JOIN core.ledger_accounts a ON a.id=e.account_id WHERE e.batch_id=original AND a.kind=CASE WHEN source.posting_kind='SYNTHETIC_FUNDING' THEN 'SETTLEMENT' ELSE 'CONTROL' END AND (CASE WHEN source.posting_kind='PERIODIC_FEE' THEN e.delta>0 ELSE e.delta<0 END))<>1 THEN RAISE EXCEPTION 'Original funding legs required'; END IF;
 IF p_details->>'kind' IS DISTINCT FROM (CASE WHEN source.posting_kind='SYNTHETIC_FUNDING' THEN 'FULL_SYNTHETIC_FUNDING_REVERSAL_V1' ELSE 'FULL_PERIODIC_REVERSAL_V1' END) OR p_details->>'label' IS DISTINCT FROM 'SYNTHETIC' OR (p_details->>'formatVersion')::integer IS DISTINCT FROM 1 OR execution IS NULL OR execution='00000000-0000-0000-0000-000000000000'::uuid OR execution=original OR execution IS DISTINCT FROM p_approval OR p_details->'currency' IS DISTINCT FROM jsonb_build_object('code','TST','scale',2) OR length(p_details->>'reason') NOT BETWEEN 4 AND 240 OR encode(sha256(convert_to(core.periodic_policy_canonical(p_details),'UTF8')),'hex')<>p_digest THEN RAISE EXCEPTION 'Exact correction command digest required'; END IF;
 -- Both original-source and all financial account locks are held before checking live authority.
 IF p_maker=p_checker OR NOT core.approved_change_fact(p_approval,'FINANCE_CORRECTION',original,p_digest,p_maker,p_checker) OR NOT core.finance_standing(p_maker,false,true) OR NOT core.finance_standing(p_checker,true,true) THEN RAISE EXCEPTION 'Current independent exact correction approval required'; END IF;
 IF (now() AT TIME ZONE 'UTC')::date<>(clock_timestamp() AT TIME ZONE 'UTC')::date THEN RAISE EXCEPTION 'Retry original correction in current UTC date'; END IF;
 SELECT r.batch_id,r.created INTO target,made FROM core.reverse_batch(execution,original,p_approval,p_maker,p_checker) r;
 IF NOT made THEN RAISE EXCEPTION 'Unrecorded existing correction requires investigation'; END IF;
 IF (now() AT TIME ZONE 'UTC')::date<>(clock_timestamp() AT TIME ZONE 'UTC')::date THEN RAISE EXCEPTION 'Retry original correction in current UTC date'; END IF;
 INSERT INTO core.finance_correction_receipts(execution_id,approval_id,original_batch_id,batch_id,details,details_digest,maker_person,checker_person) VALUES(execution,p_approval,original,target,p_details,p_digest,p_maker,p_checker);
 RETURN QUERY SELECT target,true;
END $$;

CREATE OR REPLACE FUNCTION core.reverse_batch(p_operation uuid,p_original uuid,p_approval uuid,p_maker uuid,p_checker uuid)
RETURNS TABLE(batch_id uuid,created boolean) LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE legs jsonb;
BEGIN
 IF p_maker IS NULL OR p_checker IS NULL OR p_maker=p_checker THEN RAISE EXCEPTION 'Independent correction approval required'; END IF;
 PERFORM pg_advisory_xact_lock(hashtextextended(p_original::text,1));
 IF NOT EXISTS(SELECT 1 FROM core.journal_batches WHERE id=p_original AND posting_kind NOT IN ('CORRECTION','EXTERNAL_PAYMENT','EXTERNAL_RETURN','INBOUND_CREDIT','INBOUND_SUSPENSE','SUSPENSE_RELEASE')) THEN RAISE EXCEPTION 'Original journal batch required'; END IF;
 IF EXISTS(SELECT 1 FROM core.journal_batches WHERE id=p_original AND posting_kind IN ('PERIODIC_FEE','PERIODIC_ACCRUAL')) THEN
  PERFORM 1 FROM core.ledger_accounts WHERE id IN(SELECT account_id FROM core.journal_entries WHERE core.journal_entries.batch_id=p_original) ORDER BY id FOR UPDATE;
  IF NOT core.approved_change_fact(p_approval,'FINANCE_CORRECTION',p_original,NULL,p_maker,p_checker) THEN RAISE EXCEPTION 'Exact approved Finance periodic correction required';END IF;
  IF NOT core.finance_standing(p_maker,false,true) THEN RAISE EXCEPTION 'Current Finance role required'; END IF;IF NOT core.finance_standing(p_checker,true,true) THEN RAISE EXCEPTION 'Current Finance role required'; END IF;
  PERFORM core.periodic_period_receipt((SELECT finalization_id FROM core.periodic_postings WHERE core.periodic_postings.batch_id=p_original));
 END IF;
 INSERT INTO core.correction_receipts VALUES(p_approval,p_original,p_maker,p_checker) ON CONFLICT(approval_id) DO NOTHING;
 IF NOT EXISTS(SELECT 1 FROM core.correction_receipts WHERE approval_id=p_approval AND original_batch=p_original AND maker_person=p_maker AND checker_person=p_checker) THEN RAISE EXCEPTION 'Correction approval conflict'; END IF;
 SELECT jsonb_agg(jsonb_build_object('accountId',account_id,'delta',-delta) ORDER BY account_id) INTO legs FROM core.journal_entries WHERE core.journal_entries.batch_id=p_original;
 RETURN QUERY SELECT * FROM core.post(p_operation,'CORRECTION',legs,NULL,p_original);
END $$;

CREATE OR REPLACE FUNCTION core.execute_liquidity_action(p_details jsonb,p_digest text,p_maker uuid,p_checker uuid) RETURNS TABLE(batch_id uuid,created boolean)
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE a jsonb;execution uuid:=(p_details->>'executionId')::uuid;amount bigint;saved core.liquidity_action_receipts;policy jsonb;today numeric;
 src uuid:='4f1a780b-3e31-48ef-a294-00000000f1d0';dst uuid:='4f1a780b-3e31-48ef-a294-000000000003';target uuid;BEGIN
 IF execution IS NULL THEN RAISE EXCEPTION 'Exact liquidity action details required'; END IF;
 PERFORM pg_advisory_xact_lock(hashtextextended('core.liquidity-actions',0));
 SELECT * INTO saved FROM core.liquidity_action_receipts WHERE execution_id=execution;
 IF FOUND THEN
  IF saved.details<>p_details OR saved.details_digest<>p_digest OR saved.maker_person<>p_maker OR saved.checker_person<>p_checker THEN RAISE EXCEPTION 'Liquidity action receipt identity conflict'; END IF;
  RETURN QUERY SELECT saved.batch_id,false;RETURN;
 END IF;
 IF p_details->>'kind' IS DISTINCT FROM 'SETTLEMENT_PREFUNDING' OR p_details->>'fromAccount' IS DISTINCT FROM src::text OR p_details->>'toAccount' IS DISTINCT FROM dst::text
  OR p_details->>'currency' IS DISTINCT FROM 'TST' OR p_details->>'label' IS DISTINCT FROM 'SYNTHETIC' OR NOT core.minor_text(p_details->'amountMinor')
  OR p_digest IS DISTINCT FROM encode(sha256(convert_to(core.periodic_policy_canonical(p_details),'UTF8')),'hex') THEN RAISE EXCEPTION 'Exact liquidity action details required'; END IF;
 amount:=(p_details->>'amountMinor')::bigint;
 IF amount<=0 THEN RAISE EXCEPTION 'Exact liquidity action details required'; END IF;
 IF p_maker IS NULL OR p_checker IS NULL OR p_maker=p_checker THEN RAISE EXCEPTION 'Independent liquidity approval required'; END IF;
 IF NOT core.finance_standing(p_maker,false,false) OR NOT core.finance_standing(p_checker,true,false) THEN
  RAISE EXCEPTION 'Current Finance maker and approver required'; END IF;
 -- The Finance approval must bind exactly these details, people and a recent approval.
 a:=nullif(current_setting('bank.liquidity_approval',true),'')::jsonb;
 IF a IS NULL OR jsonb_typeof(a) IS DISTINCT FROM 'object' OR a->>'actionId' IS DISTINCT FROM execution::text OR a->'details' IS DISTINCT FROM p_details OR a->>'digest' IS DISTINCT FROM p_digest
  OR a->>'amountMinor' IS DISTINCT FROM amount::text OR a->>'makerPerson' IS DISTINCT FROM p_maker::text OR a->>'checkerPerson' IS DISTINCT FROM p_checker::text
  OR a->>'outcome' IS DISTINCT FROM 'APPROVED' OR NOT coalesce((a->>'decidedAt')::timestamptz>clock_timestamp()-interval '15 minutes',false) THEN RAISE EXCEPTION 'Approved liquidity action required'; END IF;
 -- Approved limits are re-checked at the balance authority.
 policy:=a->'policy';
 IF jsonb_typeof(policy) IS DISTINCT FROM 'object' OR (policy->>'version')::integer IS DISTINCT FROM (p_details->>'policyVersion')::integer OR amount>(policy->'limits'->>'maxActionMinor')::numeric THEN RAISE EXCEPTION 'Liquidity action exceeds the approved per-action limit'; END IF;
 SELECT coalesce(sum(r.amount_minor),0) INTO today FROM core.liquidity_action_receipts r WHERE (r.recorded_at AT TIME ZONE 'UTC')::date=(clock_timestamp() AT TIME ZONE 'UTC')::date;
 IF today+amount>(policy->'limits'->>'maxDailyActionMinor')::numeric THEN RAISE EXCEPTION 'Liquidity action exceeds the approved daily limit'; END IF;
 PERFORM 1 FROM core.ledger_accounts WHERE id IN (src,dst) ORDER BY id FOR UPDATE;
 IF EXISTS(SELECT 1 FROM core.ledger_accounts WHERE id IN (src,dst) AND (state<>'ACTIVE' OR (id=src AND debit_blocked) OR (id=dst AND credit_blocked))) THEN RAISE EXCEPTION 'Liquidity accounts unavailable'; END IF;
 target:=gen_random_uuid();
 INSERT INTO core.journal_batches(id,operation_id,posting_kind,fingerprint,business_date) VALUES(target,execution,'LIQUIDITY_PREFUNDING',p_digest,(clock_timestamp() AT TIME ZONE 'UTC')::date);
 UPDATE core.ledger_accounts SET booked=booked-amount,version=version+1 WHERE id=src;
 UPDATE core.ledger_accounts SET booked=booked+amount,version=version+1 WHERE id=dst;
 INSERT INTO core.journal_entries VALUES(target,src,-amount),(target,dst,amount);
 INSERT INTO core.liquidity_action_receipts VALUES(execution,target,p_details,p_digest,amount,p_maker,p_checker,clock_timestamp());
 RETURN QUERY SELECT target,true;
END $$;

-- Finance presents its approval and the policy's limits with the booking.
CREATE OR REPLACE FUNCTION finance.liquidity_action_command(p_actor jsonb,p_person uuid,p_action uuid) RETURNS jsonb LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog AS $$
DECLARE r record;BEGIN
 PERFORM finance.require_liquidity(p_actor,p_person,ARRAY['finance_adjuster','finance_approver']);
 SELECT a.details,a.digest,a.amount_minor,c.maker_person,d.checker_person,d.outcome,d.decided_at INTO r FROM finance.liquidity_actions a JOIN finance.liquidity_action_confirmations c ON c.action_id=a.id
  JOIN finance.liquidity_action_decisions d ON d.action_id=a.id WHERE a.id=p_action;
 IF NOT FOUND OR r.outcome<>'APPROVED' THEN RAISE EXCEPTION 'Approved liquidity action required'; END IF;
 RETURN jsonb_build_object('details',r.details,'digest',r.digest,'maker',r.maker_person,'checker',r.checker_person,
  'approval',jsonb_build_object('actionId',p_action,'details',r.details,'digest',r.digest,'amountMinor',r.amount_minor::text,'makerPerson',r.maker_person,
   'checkerPerson',r.checker_person,'outcome',r.outcome,'decidedAt',finance.utc(r.decided_at),
   'policy',(SELECT jsonb_build_object('version',p.version,'limits',p.document->'limits') FROM finance.liquidity_policies p WHERE p.version=(r.details->>'policyVersion')::integer)));
END $$;

REVOKE ALL ON FUNCTION core.minor_text(jsonb),core.approved_change_fact(uuid,text,uuid,text,uuid,uuid),core.finance_standing(uuid,boolean,boolean) FROM PUBLIC;
-- The ledger re-evaluates them after a booking statement has its locks (with controls' answers reported again).
GRANT EXECUTE ON FUNCTION core.approved_change_fact(uuid,text,uuid,text,uuid,uuid),core.finance_standing(uuid,boolean,boolean) TO bank_core;
