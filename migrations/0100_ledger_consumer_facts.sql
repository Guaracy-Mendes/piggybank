-- P5 step 9A (ADR 0003): the ledger's consumer workspace and delegations use their own facts.
--
-- The consumer functions checked the customer's person link in controls.person_links (through
-- documents.require_periodic_actor), created approval challenges in controls.approval_challenges and consumed or read
-- step-up proofs in identity.step_up_proofs; the delegation views formatted times with controls.utc_text. Instead:
--  * core keeps its own projection of person links (core.identity_people). The ledger service records the link
--    controls reports for the acting customer before each consumer request (core.record_identity_person); links never
--    change, and existing ones were copied once. Scheduled work re-checks stored actors against the projection;
--  * core.consumer_authorize records the authorization and its challenge id only; the ledger service then registers
--    the challenge with controls (`POST /internal/v1/controls/intent-challenges`, or in process);
--  * the ledger service asks controls to bind or check the customer's step-up proof
--    (`/internal/v1/controls/step-ups/consumption`, `/step-ups/readiness`) and reports the answer for the statement
--    (`bank.step_up`: {operationId, challengeId, digest, state BOUND|READY, until}), as other owners report grants;
--  * core.utc_text is core's own copy of the shared time format.

CREATE FUNCTION core.utc_text(p_at timestamptz) RETURNS text LANGUAGE sql IMMUTABLE STRICT SET search_path=pg_catalog AS
$$ SELECT to_char(p_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"') $$;

CREATE OR REPLACE FUNCTION core.delegation_json(d core.account_delegations) RETURNS jsonb LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 SELECT jsonb_build_object('id',d.id,'accountId',d.account_id,'ownerPersonId',d.owner_person,'delegatePersonId',d.delegate_person,'authority',d.authority,
  'paymentLimit',CASE WHEN d.payment_limit_minor IS NULL THEN NULL ELSE jsonb_build_object('minorUnits',d.payment_limit_minor::text,'currency',jsonb_build_object('code','TST','scale',2)) END,
  'state',CASE WHEN d.revoked_at IS NOT NULL THEN 'REVOKED' WHEN d.expires_at<=clock_timestamp() THEN 'EXPIRED' ELSE 'ACTIVE' END,
  'expiresAt',core.utc_text(d.expires_at),'revokedAt',core.utc_text(d.revoked_at),'createdAt',core.utc_text(d.created_at)) $$;

CREATE OR REPLACE FUNCTION core.delegate_reference(p_person uuid) RETURNS jsonb LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE r core.delegate_references;alphabet text:='ABCDEFGHJKLMNPQRSTUVWXYZ23456789';code text;BEGIN
 SELECT * INTO r FROM core.delegate_references WHERE person_id=p_person AND expires_at>clock_timestamp()+interval '1 hour' ORDER BY expires_at DESC LIMIT 1;
 IF NOT FOUND THEN
  code:='DLG-'||(SELECT string_agg(substr(alphabet,1+get_byte(b,i)%32,1),'' ORDER BY i) FROM (SELECT uuid_send(gen_random_uuid()) b) x,unnest(ARRAY[0,1,2,3,4,5,10,11]) i);
  INSERT INTO core.delegate_references VALUES(code,p_person,clock_timestamp(),clock_timestamp()+interval '24 hours') RETURNING * INTO r;
 END IF;
 RETURN jsonb_build_object('reference',r.code,'expiresAt',core.utc_text(r.expires_at));
END $$;

-- ===================== person links =====================

CREATE TABLE core.identity_people(issuer text NOT NULL,subject text NOT NULL,person_id uuid NOT NULL,recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),PRIMARY KEY(issuer,subject));
CREATE INDEX identity_people_person ON core.identity_people(person_id);
CREATE TRIGGER immutable_identity_people BEFORE UPDATE OR DELETE OR TRUNCATE ON core.identity_people FOR EACH STATEMENT EXECUTE FUNCTION core.immutable_journal();
REVOKE ALL ON core.identity_people FROM bank_core;
GRANT SELECT ON core.identity_people TO bank_core;
INSERT INTO core.identity_people(issuer,subject,person_id) SELECT issuer,subject,person_id FROM controls.person_links ON CONFLICT DO NOTHING;

-- Records the link controls reported (idempotent; an identity never moves to another person).
CREATE FUNCTION core.record_identity_person(p_issuer text,p_subject text,p_person uuid) RETURNS void
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,core AS $$ BEGIN
 IF coalesce(length(p_issuer),0)=0 OR coalesce(length(p_subject),0)=0 OR p_person IS NULL THEN RAISE EXCEPTION 'Invalid person link' USING ERRCODE='22023'; END IF;
 INSERT INTO core.identity_people(issuer,subject,person_id) VALUES(p_issuer,p_subject,p_person) ON CONFLICT DO NOTHING;
 IF NOT EXISTS(SELECT 1 FROM core.identity_people WHERE issuer=p_issuer AND subject=p_subject AND person_id=p_person) THEN RAISE EXCEPTION 'Person link conflict' USING ERRCODE='23505'; END IF;
END $$;

CREATE OR REPLACE FUNCTION core.consumer_actor(p_actor jsonb,p_person uuid) RETURNS void LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,core AS $$ BEGIN
 IF p_actor->>'trust' IS DISTINCT FROM 'CUSTOMER' THEN RAISE EXCEPTION 'Current trust context required'; END IF;
 IF p_person IS NULL OR NOT EXISTS(SELECT 1 FROM core.identity_people WHERE issuer=p_actor->>'issuer' AND subject=p_actor->>'subject' AND person_id=p_person) THEN
  RAISE EXCEPTION 'Current canonical identity required'; END IF;
 IF p_actor->>'clientId' IS NULL OR p_actor->>'clientId' NOT IN('customer-web','bank-mobile') THEN RAISE EXCEPTION 'Customer channel required';END IF;
END $$;

-- ===================== approvals =====================

-- Whether controls reported, for this statement, the customer's step-up proof for this operation, challenge and intent
-- in state p_state (BOUND: bound to the operation and valid until `until`; READY: unexpired and usable by it).
CREATE FUNCTION core.step_up_fact(p_operation uuid,p_challenge uuid,p_digest text,p_state text) RETURNS boolean
LANGUAGE plpgsql STABLE SET search_path=pg_catalog AS $$
DECLARE f jsonb:=nullif(current_setting('bank.step_up',true),'')::jsonb;BEGIN
 IF f IS NULL OR jsonb_typeof(f) IS DISTINCT FROM 'object' THEN RETURN false; END IF;
 RETURN f->>'operationId'=p_operation::text AND f->>'challengeId'=p_challenge::text AND f->>'digest'=p_digest AND f->>'state'=p_state
  AND (p_state<>'BOUND' OR coalesce((f->>'until')::timestamptz>clock_timestamp(),false));
END $$;

CREATE OR REPLACE FUNCTION core.consumer_authorize(p_actor jsonb,p_person uuid,p_action text,p_details jsonb) RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE target uuid:=gen_random_uuid();challenge uuid:=gen_random_uuid();digest text;BEGIN
 PERFORM core.consumer_actor(p_actor,p_person);digest:=encode(sha256(convert_to(core.periodic_policy_canonical(jsonb_build_object('action',p_action,'details',p_details)),'UTF8')),'hex');
 INSERT INTO core.consumer_authorizations(id,person_id,actor_context,action,details,digest,challenge_id) VALUES(target,p_person,p_actor,p_action,p_details,digest,challenge);
 RETURN jsonb_build_object('id',target,'action',p_action,'details',p_details,'digest',digest,'approvalUrl','/auth/customer/step-up/'||challenge,'expiresAt',clock_timestamp()+interval '3 minutes','approvalReady',false);
END $$;

CREATE OR REPLACE FUNCTION core.consumer_approval(p_actor jsonb,p_person uuid,p_id uuid,p_action text) RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE a core.consumer_authorizations;BEGIN
 PERFORM core.consumer_actor(p_actor,p_person);SELECT * INTO STRICT a FROM core.consumer_authorizations WHERE id=p_id AND person_id=p_person FOR SHARE;
 IF a.action IS DISTINCT FROM p_action OR a.actor_context->>'issuer' IS DISTINCT FROM p_actor->>'issuer' OR a.actor_context->>'subject' IS DISTINCT FROM p_actor->>'subject' OR a.actor_context->>'clientId' IS DISTINCT FROM p_actor->>'clientId' OR a.expires_at<=clock_timestamp() THEN RAISE EXCEPTION 'Current exact action authorization required';END IF;
 IF a.digest IS DISTINCT FROM encode(sha256(convert_to(core.periodic_policy_canonical(jsonb_build_object('action',a.action,'details',a.details)),'UTF8')),'hex') THEN RAISE EXCEPTION 'Authorization integrity conflict';END IF;
 IF EXISTS(SELECT 1 FROM core.consumer_commands WHERE person_id=p_person AND input->>'authorizationId'=a.id::text) THEN RAISE EXCEPTION 'Authorization already executed; replay the original request key';END IF;
 IF NOT core.step_up_fact(a.id,a.challenge_id,a.digest,'BOUND') THEN RAISE EXCEPTION 'Fresh action-bound issuer reauthentication required';END IF;RETURN a.details;
END $$;

CREATE OR REPLACE FUNCTION core.consumer_authorization(p_actor jsonb,p_person uuid,p_id uuid) RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE a core.consumer_authorizations;BEGIN PERFORM core.consumer_actor(p_actor,p_person);SELECT * INTO STRICT a FROM core.consumer_authorizations WHERE id=p_id AND person_id=p_person AND actor_context->>'issuer'=p_actor->>'issuer' AND actor_context->>'subject'=p_actor->>'subject' AND actor_context->>'clientId'=p_actor->>'clientId';RETURN jsonb_build_object('id',a.id,'action',a.action,'details',a.details,'digest',a.digest,'approvalUrl','/auth/customer/step-up/'||a.challenge_id,'expiresAt',a.expires_at,'receipt',(SELECT result FROM core.consumer_commands WHERE person_id=p_person AND input->>'authorizationId'=a.id::text LIMIT 1),'approvalReady',a.expires_at>clock_timestamp() AND (core.step_up_fact(a.id,a.challenge_id,a.digest,'READY') OR core.step_up_fact(a.id,a.challenge_id,a.digest,'BOUND')));END $$;

REVOKE ALL ON FUNCTION core.utc_text(timestamptz),core.record_identity_person(text,text,uuid),core.step_up_fact(uuid,uuid,text,text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION core.record_identity_person(text,text,uuid) TO bank_core;
