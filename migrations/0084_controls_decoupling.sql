-- owner: controls (identity, controls) and data. Microservices P5 step 3 (ADR 0003), part A: controls' functions stop
-- reading or writing other services' schemas. Expand-only: each superseded signature keeps its name and arguments but
-- now refuses to run (SQLSTATE 0A000), and its grants are revoked, so no caller can depend on it any more.
--  * controls.canonical: controls' own copy of the pure canonical-JSON function it borrowed from core.
--  * Facts that only the ledger holds (account ownership, party and contact activity) come from the ledger's internal
--    API through the calling service and are passed in. The functions still decide; they no longer look the facts up.
--  * assisted_permits drops its ownership lookup: the caller grants only when the ledger's ResourceAuthority lists the
--    represented customer as an owner (Entitlements::authorize), so the lookup could never deny.
--  * complete_recovery records a recovery.completed event in controls' outbox. data consumes it and queues the
--    customer notice (data.recovery_completed), instead of controls writing data's tables.
--  * identity.contact_code_issue (direct write to the simulator mailbox) is retired: codes are always handed to the
--    notification service (identity.contact_code_handoff_issue, 0082).

CREATE FUNCTION controls.canonical(p_value jsonb) RETURNS text
LANGUAGE plpgsql IMMUTABLE STRICT SET search_path=pg_catalog,controls AS $$
DECLARE result text;
BEGIN
 CASE jsonb_typeof(p_value)
 WHEN 'object' THEN SELECT '{'||coalesce(string_agg(to_jsonb(k)::text||':'||controls.canonical(v),',' ORDER BY k COLLATE "C"),'')||'}' INTO result FROM jsonb_each(p_value) AS t(k,v);
 WHEN 'array' THEN SELECT '['||coalesce(string_agg(controls.canonical(v),',' ORDER BY n),'')||']' INTO result FROM jsonb_array_elements(p_value) WITH ORDINALITY AS t(v,n);
 ELSE result:=p_value::text;
 END CASE;
 RETURN result;
END $$;
REVOKE ALL ON FUNCTION controls.canonical(jsonb) FROM PUBLIC;

CREATE OR REPLACE FUNCTION controls.case_changed(p_case uuid,p_actor jsonb,p_action text) RETURNS void
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
DECLARE c controls.cases;e jsonb;target uuid:=gen_random_uuid();stamp text:=to_char(clock_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"');BEGIN
 SELECT * INTO STRICT c FROM controls.cases WHERE id=p_case;
 e:=jsonb_build_object('eventId',target,'eventType','case.changed','schemaVersion',1,'producer','controls','aggregateId',c.id,'aggregateVersion',c.version,'occurredAt',stamp,
  'correlationId',c.id,'causationId',c.id::text,'data',jsonb_build_object('caseId',c.id,'state',c.state,'severity',c.severity,'queue',c.queue));
 INSERT INTO controls.outbox(event_id,aggregate_id,aggregate_version,document,fingerprint) VALUES(target,c.id,c.version,e,encode(sha256(convert_to(controls.canonical(e),'UTF8')),'hex'));
 PERFORM controls.append_audit(gen_random_uuid(),'cases',jsonb_build_object('actorIssuer',coalesce(p_actor->>'issuer','urn:piggybank:worker'),'actorSubject',coalesce(p_actor->>'subject','monitoring'),
  'actorPersonId',NULL,'representedParty',NULL,'action',p_action,'resource',c.id::text,'outcome','RECORDED','policyVersion','synthetic-v1','reasonCode','DOMAIN_EVENT','correlationId',c.id,'occurredAt',stamp));
END $$;

CREATE OR REPLACE FUNCTION controls.assisted_permits(p_session uuid,p_staff uuid,p_customer uuid,p_account uuid,p_operation text) RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
DECLARE s controls.assisted_sessions;ok boolean:=false;why text;BEGIN
 SELECT * INTO s FROM controls.assisted_sessions WHERE id=p_session;
 IF NOT FOUND THEN RETURN false; END IF;
 IF s.staff_person<>p_staff OR s.customer_person<>p_customer THEN why:='SESSION_PARTY_MISMATCH';
 ELSIF controls.assisted_state(s)<>'AUTHORIZED' THEN why:='SESSION_NOT_ACTIVE';
 ELSIF NOT EXISTS(SELECT 1 FROM controls.channel_policies WHERE channel=s.channel AND p_operation=ANY(operations)) THEN why:='OPERATION_NOT_ENABLED_FOR_CHANNEL';
 ELSE ok:=true;why:='CHANNEL_POLICY';
 END IF;
 INSERT INTO controls.assisted_actions VALUES(s.id,p_operation,p_account,CASE WHEN ok THEN 'ALLOWED' ELSE 'DENIED' END,why,clock_timestamp());
 RETURN ok;
END $$;

-- p_customer_owns: the ledger lists at least one current owner relationship for the customer.
CREATE FUNCTION controls.open_assisted_session(p_actor jsonb,p_person uuid,p_key uuid,p_data jsonb,p_customer_owns boolean) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
DECLARE s controls.assisted_sessions;pol controls.channel_policies;customer uuid;BEGIN
 PERFORM controls.require_staff(p_actor,p_person,ARRAY['assisted_service']);
 IF p_key IS NULL OR jsonb_typeof(p_data)<>'object' OR EXISTS(SELECT 1 FROM jsonb_object_keys(p_data) k WHERE k NOT IN ('channel','customerPerson','verification','purpose'))
 THEN RAISE EXCEPTION 'Invalid assisted session' USING ERRCODE='22023'; END IF;
 SELECT * INTO s FROM controls.assisted_sessions WHERE staff_person=p_person AND request_key=p_key;
 IF FOUND THEN
  IF s.customer_person<>(p_data->>'customerPerson')::uuid OR s.channel<>p_data->>'channel' THEN RAISE EXCEPTION 'Assisted session key conflict'; END IF;
  RETURN controls.assisted_json(s,true);
 END IF;
 SELECT * INTO pol FROM controls.channel_policies WHERE channel=p_data->>'channel';
 IF NOT FOUND THEN RAISE EXCEPTION 'Unknown channel' USING ERRCODE='22023'; END IF;
 IF NOT (p_data->>'verification')=ANY(pol.verification_methods) THEN RAISE EXCEPTION 'Verification method not permitted for this channel' USING ERRCODE='22023'; END IF;
 customer:=(p_data->>'customerPerson')::uuid;
 IF customer=p_person THEN RAISE EXCEPTION 'Staff cannot assist themselves'; END IF;
 IF NOT coalesce(p_customer_owns,false) THEN RAISE EXCEPTION 'Customer not found' USING ERRCODE='P0002'; END IF;
 INSERT INTO controls.assisted_sessions(id,channel,staff_person,staff_actor,customer_person,verification,purpose,request_key,state,authorization_deadline)
  VALUES(gen_random_uuid(),pol.channel,p_person,p_actor,customer,p_data->>'verification',trim(p_data->>'purpose'),p_key,'AWAITING_CUSTOMER',clock_timestamp()+interval '10 minutes') RETURNING * INTO s;
 INSERT INTO controls.assisted_session_history VALUES(s.id,s.state,p_person,clock_timestamp());
 PERFORM controls.append_audit(gen_random_uuid(),'assisted',jsonb_build_object('actorIssuer',p_actor->>'issuer','actorSubject',p_actor->>'subject','actorPersonId',p_person,
  'representedParty',customer,'action','assisted.opened','resource',s.id::text,'outcome','ALLOWED','policyVersion','CHANNEL_POLICY_V1','reasonCode',s.channel,'correlationId',s.id,
  'occurredAt',controls.utc_text(clock_timestamp())));
 RETURN controls.assisted_json(s,true);
END $$;
CREATE OR REPLACE FUNCTION controls.open_assisted_session(p_actor jsonb,p_person uuid,p_key uuid,p_data jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,controls AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the ledger ownership fact (P5)' USING ERRCODE='0A000'; END $$;

-- p_owned: the person's own ACTIVE accounts, as the ledger lists them.
CREATE FUNCTION identity.consent_authorize(p_actor jsonb,p_person uuid,p_id uuid,p_approve boolean,p_accounts uuid[],p_owned uuid[]) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,identity AS $$
DECLARE k identity.consents;accounts uuid[];BEGIN
 IF p_actor->>'trust' IS DISTINCT FROM 'CUSTOMER' THEN RAISE EXCEPTION 'Customer authorization required' USING ERRCODE='42501'; END IF;
 PERFORM 1 FROM controls.person_links WHERE issuer=p_actor->>'issuer' AND subject=p_actor->>'subject' AND person_id=p_person;
 IF NOT FOUND THEN RAISE EXCEPTION 'Current canonical identity required'; END IF;
 SELECT * INTO k FROM identity.consents WHERE id=p_id FOR UPDATE;
 IF NOT FOUND OR (k.person_id IS NOT NULL AND k.person_id<>p_person) THEN RAISE EXCEPTION 'Consent not found' USING ERRCODE='P0002'; END IF;
 IF k.state IN ('ACTIVE','REJECTED') AND k.person_id=p_person THEN RETURN identity.consent_json(k,false); END IF;
 IF identity.consent_state(k)<>'AWAITING_AUTHORIZATION' THEN RAISE EXCEPTION 'Consent request is no longer open' USING ERRCODE='P0002'; END IF;
 IF NOT EXISTS(SELECT 1 FROM identity.partner_clients WHERE id=k.client_ref AND state='ACTIVE') THEN RAISE EXCEPTION 'Partner client unavailable' USING ERRCODE='42501'; END IF;
 IF p_approve THEN
  SELECT array_agg(DISTINCT a ORDER BY a) INTO accounts FROM unnest(p_accounts) a;
  -- Only accounts the customer owns outright; delegated authority cannot be passed on to a partner.
  IF cardinality(accounts) IS NULL OR cardinality(accounts)>10 OR EXISTS(SELECT 1 FROM unnest(accounts) a WHERE NOT a=ANY(coalesce(p_owned,'{}')))
  THEN RAISE EXCEPTION 'Choose between one and ten of your own active accounts' USING ERRCODE='22023'; END IF;
  UPDATE identity.consents SET state='ACTIVE',person_id=p_person,issuer=p_actor->>'issuer',subject=p_actor->>'subject',account_ids=accounts,authorized_at=clock_timestamp(),
   expires_at=clock_timestamp()+make_interval(days=>duration_days),version=version+1 WHERE id=p_id RETURNING * INTO k;
  PERFORM identity.enqueue_consent_callback(k,'consent.authorized');
 ELSE
  UPDATE identity.consents SET state='REJECTED',person_id=p_person,issuer=p_actor->>'issuer',subject=p_actor->>'subject',version=version+1 WHERE id=p_id RETURNING * INTO k;
  PERFORM identity.enqueue_consent_callback(k,'consent.rejected');
 END IF;
 INSERT INTO identity.consent_history VALUES(k.id,k.state,'CUSTOMER',p_person,CASE WHEN p_approve THEN 'AUTHORIZED' ELSE 'REJECTED' END,clock_timestamp());
 PERFORM controls.append_audit(gen_random_uuid(),'partners',jsonb_build_object('actorIssuer',p_actor->>'issuer','actorSubject',p_actor->>'subject','actorPersonId',p_person,
  'representedParty',p_person,'action',CASE WHEN p_approve THEN 'consent.authorized' ELSE 'consent.rejected' END,'resource',k.id::text,'outcome','ALLOWED','policyVersion','PARTNER_POLICY_V1',
  'reasonCode',k.client_id,'correlationId',k.id,'occurredAt',controls.utc_text(clock_timestamp())));
 RETURN identity.consent_json(k,false);
END $$;
CREATE OR REPLACE FUNCTION identity.consent_authorize(p_actor jsonb,p_person uuid,p_id uuid,p_approve boolean,p_accounts uuid[]) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,identity AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the ledger ownership facts (P5)' USING ERRCODE='0A000'; END $$;

-- Recovery facts from the ledger: {"customerKnown":bool,"contactChangedRecently":bool,"ownedAccounts":[uuid,...]}.
CREATE FUNCTION controls.recovery_facts_valid(p_facts jsonb) RETURNS boolean
LANGUAGE sql IMMUTABLE SET search_path=pg_catalog AS $$
 SELECT jsonb_typeof(p_facts)='object' AND NOT EXISTS(SELECT 1 FROM jsonb_object_keys(p_facts) k WHERE k NOT IN ('customerKnown','contactChangedRecently','ownedAccounts'))
  AND jsonb_typeof(p_facts->'customerKnown')='boolean' AND jsonb_typeof(p_facts->'contactChangedRecently')='boolean' AND jsonb_typeof(p_facts->'ownedAccounts')='array'
  AND NOT EXISTS(SELECT 1 FROM jsonb_array_elements(p_facts->'ownedAccounts') a WHERE jsonb_typeof(a)<>'string' OR a#>>'{}' !~ '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$') $$;
REVOKE ALL ON FUNCTION controls.recovery_facts_valid(jsonb) FROM PUBLIC;

CREATE FUNCTION controls.recovery_risk(p_person uuid,p_facts jsonb) RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
DECLARE signals text[]:='{}';BEGIN
 IF NOT controls.recovery_facts_valid(p_facts) THEN RAISE EXCEPTION 'Invalid recovery facts' USING ERRCODE='22023'; END IF;
 IF (p_facts->>'contactChangedRecently')::boolean THEN signals:=array_append(signals,'CONTACT_CHANGED_WITHIN_7_DAYS'); END IF;
 IF EXISTS(SELECT 1 FROM controls.monitoring_alerts a JOIN controls.cases c ON c.id=a.case_id
   WHERE a.account_id IN (SELECT (x#>>'{}')::uuid FROM jsonb_array_elements(p_facts->'ownedAccounts') x) AND c.state<>'CLOSED') THEN signals:=array_append(signals,'OPEN_MONITORING_ALERT'); END IF;
 IF EXISTS(SELECT 1 FROM controls.recovery_requests WHERE person_id=p_person AND state='EXECUTED' AND executed_at>clock_timestamp()-interval '30 days') THEN signals:=array_append(signals,'RECOVERY_WITHIN_30_DAYS'); END IF;
 RETURN jsonb_build_object('level',CASE WHEN cardinality(signals)=0 THEN 'LOW' ELSE 'HIGH' END,'signals',to_jsonb(signals),'policy','SYNTHETIC_RECOVERY_POLICY_V1','evaluatedAt',controls.utc_text(clock_timestamp()));
END $$;
CREATE OR REPLACE FUNCTION controls.recovery_risk(p_person uuid) RETURNS jsonb
LANGUAGE plpgsql STABLE SET search_path=pg_catalog,controls AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the ledger recovery facts (P5)' USING ERRCODE='0A000'; END $$;

-- Who a recovery request is for, so the caller can ask the ledger about that customer first. It never refuses (an
-- unknown or malformed customer yields nulls): request_recovery repeats every check, in its own order.
CREATE FUNCTION controls.recovery_subject(p_actor jsonb,p_person uuid,p_data jsonb) RETURNS jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
DECLARE customer uuid;link controls.person_links;BEGIN
 BEGIN
  customer:=CASE WHEN p_actor->>'trust'='CUSTOMER' THEN p_person ELSE (p_data->>'personId')::uuid END;
 EXCEPTION WHEN invalid_text_representation THEN customer:=NULL;
 END;
 SELECT * INTO link FROM controls.person_links WHERE person_id=customer ORDER BY issuer LIMIT 1;
 RETURN jsonb_build_object('personId',customer,'issuer',link.issuer,'subject',link.subject);
END $$;

CREATE FUNCTION controls.request_recovery(p_actor jsonb,p_person uuid,p_key uuid,p_data jsonb,p_facts jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
DECLARE r controls.recovery_requests;target uuid:=gen_random_uuid();customer uuid;link controls.person_links;risk jsonb;self boolean:=p_actor->>'trust'='CUSTOMER';state text;made uuid;
BEGIN
 IF p_key IS NULL OR jsonb_typeof(p_data)<>'object' OR EXISTS(SELECT 1 FROM jsonb_object_keys(p_data) k WHERE k NOT IN ('personId','kind','reason','verification')) THEN RAISE EXCEPTION 'Invalid recovery request' USING ERRCODE='22023'; END IF;
 IF NOT controls.recovery_facts_valid(p_facts) THEN RAISE EXCEPTION 'Invalid recovery facts' USING ERRCODE='22023'; END IF;
 SELECT * INTO r FROM controls.recovery_requests WHERE requested_by=p_person AND request_key=p_key;
 IF FOUND THEN
  IF r.kind<>p_data->>'kind' OR r.reason<>trim(p_data->>'reason') THEN RAISE EXCEPTION 'Recovery request key conflict'; END IF;
  RETURN controls.recovery_json(r,NOT self);
 END IF;
 IF self THEN
  PERFORM 1 FROM controls.person_links WHERE issuer=p_actor->>'issuer' AND subject=p_actor->>'subject' AND person_id=p_person;
  IF NOT FOUND THEN RAISE EXCEPTION 'Current canonical identity required'; END IF;
  IF p_data->>'kind'<>'LOST_DEVICE' OR p_data ? 'personId' THEN RAISE EXCEPTION 'Customers may only revoke their own devices' USING ERRCODE='22023'; END IF;
  customer:=p_person;
 ELSE
  PERFORM controls.require_staff(p_actor,p_person,ARRAY['account_support']);
  customer:=(p_data->>'personId')::uuid;
  IF customer IS NULL OR customer=p_person THEN RAISE EXCEPTION 'Recovery for another current customer required' USING ERRCODE='22023'; END IF;
  IF p_data->>'verification' NOT IN ('VERIFIED_CONTACT','VERIFIED_EVIDENCE_REVIEW') THEN RAISE EXCEPTION 'Recorded ownership verification required' USING ERRCODE='22023'; END IF;
 END IF;
 SELECT * INTO link FROM controls.person_links WHERE person_id=customer ORDER BY issuer LIMIT 1;
 IF NOT FOUND OR (NOT self AND NOT (p_facts->>'customerKnown')::boolean) THEN RAISE EXCEPTION 'Customer identity unavailable' USING ERRCODE='P0002'; END IF;
 IF p_data->>'kind' NOT IN ('LOST_DEVICE','CREDENTIAL_RESET') OR length(trim(coalesce(p_data->>'reason',''))) NOT BETWEEN 3 AND 500 THEN RAISE EXCEPTION 'Supported recovery and reason required' USING ERRCODE='22023'; END IF;
 risk:=controls.recovery_risk(customer,p_facts);
 state:=CASE WHEN self THEN 'APPROVED' WHEN p_data->>'kind'='CREDENTIAL_RESET' OR risk->>'level'='HIGH' THEN 'PENDING_APPROVAL' ELSE 'APPROVED' END;
 INSERT INTO controls.recovery_requests(id,person_id,issuer,subject,kind,channel,requested_by,actor_context,request_key,reason,verification,risk,state)
 VALUES(target,customer,link.issuer,link.subject,p_data->>'kind',CASE WHEN self THEN 'CUSTOMER_SELF' ELSE 'STAFF_ASSISTED' END,p_person,p_actor,p_key,trim(p_data->>'reason'),
  CASE WHEN self THEN 'AUTHENTICATED_SESSION' ELSE p_data->>'verification' END,risk,state) RETURNING * INTO r;
 INSERT INTO controls.recovery_history VALUES(target,state,p_actor,clock_timestamp());
 IF state='PENDING_APPROVAL' OR risk->>'level'='HIGH' THEN
  made:=controls.open_case('SECURITY',target,customer,'security-operations',CASE WHEN state='PENDING_APPROVAL' THEN 'INDEPENDENT_RECOVERY_APPROVAL' ELSE 'REVIEW_SUSPICIOUS_RECOVERY' END,'HIGH',p_actor);
  UPDATE controls.recovery_requests SET case_id=made WHERE id=target RETURNING * INTO r;
 END IF;
 PERFORM controls.append_audit(gen_random_uuid(),'recovery',jsonb_build_object('actorIssuer',p_actor->>'issuer','actorSubject',p_actor->>'subject','actorPersonId',p_person,'representedParty',NULL,
  'action','recovery.requested','resource',target::text,'outcome',state,'policyVersion','SYNTHETIC_RECOVERY_POLICY_V1','reasonCode',risk->>'level','correlationId',target,'occurredAt',controls.utc_text(clock_timestamp())));
 RETURN controls.recovery_json(r,NOT self);
END $$;
CREATE OR REPLACE FUNCTION controls.request_recovery(p_actor jsonb,p_person uuid,p_key uuid,p_data jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,controls AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the ledger recovery facts (P5)' USING ERRCODE='0A000'; END $$;

CREATE OR REPLACE FUNCTION controls.complete_recovery(p_id uuid,p_outcome jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
DECLARE r controls.recovery_requests;e jsonb;target uuid:=gen_random_uuid();BEGIN
 SELECT * INTO r FROM controls.recovery_requests WHERE id=p_id FOR UPDATE;IF NOT FOUND THEN RAISE EXCEPTION 'Recovery unavailable' USING ERRCODE='P0002'; END IF;
 IF r.state='EXECUTED' THEN RETURN controls.recovery_json(r,true); END IF;
 IF r.state<>'APPROVED' THEN RAISE EXCEPTION 'Only an approved recovery can be executed'; END IF;
 UPDATE controls.recovery_requests SET state='EXECUTED',executed_at=clock_timestamp(),outcome=p_outcome WHERE id=p_id RETURNING * INTO r;
 -- data queues the customer notice from this event (data.recovery_completed); executed once, so version 1.
 e:=jsonb_build_object('eventId',target,'eventType','recovery.completed','schemaVersion',1,'producer','controls','aggregateId',r.id,'aggregateVersion',1,
  'occurredAt',controls.utc_text(clock_timestamp()),'correlationId',r.id,'causationId',r.id::text,'data',jsonb_build_object('recoveryId',r.id,'personId',r.person_id,'kind',r.kind));
 INSERT INTO controls.outbox(event_id,aggregate_id,aggregate_version,document,fingerprint) VALUES(target,r.id,1,e,encode(sha256(convert_to(controls.canonical(e),'UTF8')),'hex'));
 PERFORM controls.append_audit(gen_random_uuid(),'recovery',jsonb_build_object('actorIssuer','urn:piggybank:api','actorSubject','recovery-executor','actorPersonId',NULL,'representedParty',NULL,
  'action','recovery.executed','resource',p_id::text,'outcome','EXECUTED','policyVersion','SYNTHETIC_RECOVERY_POLICY_V1','reasonCode',r.kind,'correlationId',p_id,'occurredAt',controls.utc_text(clock_timestamp())));
 RETURN controls.recovery_json(r,true);
END $$;

-- data's side of recovery.completed: the same notice complete_recovery used to queue, idempotent by its dedupe key.
CREATE FUNCTION data.recovery_completed(p_recovery uuid,p_person uuid,p_kind text) RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
BEGIN
 IF p_recovery IS NULL OR p_person IS NULL OR p_kind NOT IN ('LOST_DEVICE','CREDENTIAL_RESET') THEN RAISE EXCEPTION 'Invalid recovery fact' USING ERRCODE='22023'; END IF;
 RETURN data.queue_notification('RECOVERY:'||p_recovery,p_person,'SECURITY','RECOVERY_COMPLETED',jsonb_build_object('kind',p_kind),p_recovery);
END $$;

CREATE OR REPLACE FUNCTION identity.contact_code_issue(p_issuer text,p_subject text,p_destination text,p_code text) RETURNS jsonb
LANGUAGE plpgsql SET search_path=pg_catalog,identity AS $$
BEGIN RAISE EXCEPTION 'Superseded: codes are handed to the notification service (identity.contact_code_handoff_issue)' USING ERRCODE='0A000'; END $$;

REVOKE ALL ON FUNCTION controls.open_assisted_session(jsonb,uuid,uuid,jsonb),identity.consent_authorize(jsonb,uuid,uuid,boolean,uuid[]),
 controls.recovery_risk(uuid),controls.request_recovery(jsonb,uuid,uuid,jsonb),identity.contact_code_issue(text,text,text,text) FROM PUBLIC,bank_controls,bank_identity;
REVOKE ALL ON FUNCTION controls.open_assisted_session(jsonb,uuid,uuid,jsonb,boolean),identity.consent_authorize(jsonb,uuid,uuid,boolean,uuid[],uuid[]),
 controls.recovery_risk(uuid,jsonb),controls.recovery_subject(jsonb,uuid,jsonb),controls.request_recovery(jsonb,uuid,uuid,jsonb,jsonb),data.recovery_completed(uuid,uuid,text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION controls.open_assisted_session(jsonb,uuid,uuid,jsonb,boolean),controls.recovery_subject(jsonb,uuid,jsonb),
 controls.request_recovery(jsonb,uuid,uuid,jsonb,jsonb) TO bank_controls;
GRANT EXECUTE ON FUNCTION identity.consent_authorize(jsonb,uuid,uuid,boolean,uuid[],uuid[]) TO bank_identity;
GRANT EXECUTE ON FUNCTION data.recovery_completed(uuid,uuid,text) TO bank_data;
