-- P5 step 8A (ADR 0003): payments' routing governance uses its own facts, not controls' or core's schemas.
--
-- Payments' routing functions read controls' person links and role grants (controls.require_staff), appended their
-- audit records to controls' chain directly (controls.append_audit) and asked core for the non-execution reasons.
-- Instead:
--  * staff checks use the person and current unscoped role grants controls reported for the statement
--    (`bank.actor_grants`, set by the payments service with `WITH actor AS MATERIALIZED (SELECT set_config(...))`),
--    as data (5B) and finance (7A) do;
--  * routing audit records go to controls as `audit.recorded` events (stream `routing`), which controls' audit
--    consumer appends exactly once, with the record id payments chose;
--  * payments keeps its own copy of the provider non-execution reasons. The list is part of the rail protocol both
--    owners implement; core keeps its copy for finality.

CREATE FUNCTION payments.canonical(p_value jsonb) RETURNS text
LANGUAGE plpgsql IMMUTABLE STRICT SET search_path=pg_catalog,payments AS $$
DECLARE result text;
BEGIN
 CASE jsonb_typeof(p_value)
 WHEN 'object' THEN SELECT '{'||coalesce(string_agg(to_jsonb(k)::text||':'||payments.canonical(v),',' ORDER BY k COLLATE "C"),'')||'}' INTO result FROM jsonb_each(p_value) AS t(k,v);
 WHEN 'array' THEN SELECT '['||coalesce(string_agg(payments.canonical(v),',' ORDER BY n),'')||']' INTO result FROM jsonb_array_elements(p_value) WITH ORDINALITY AS t(v,n);
 ELSE result:=p_value::text;
 END CASE;
 RETURN result;
END $$;

CREATE FUNCTION payments.utc(p timestamptz) RETURNS text LANGUAGE sql IMMUTABLE SET search_path=pg_catalog AS
$$ SELECT to_char(p AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"') $$;

-- One payments event as the only version of its aggregate.
CREATE FUNCTION payments.stage_event(p_type text,p_aggregate uuid,p_data jsonb) RETURNS uuid
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,payments AS $$
DECLARE target uuid:=gen_random_uuid();e jsonb;BEGIN
 e:=jsonb_build_object('eventId',target,'eventType',p_type,'schemaVersion',1,'producer','payments','aggregateId',p_aggregate,'aggregateVersion',1,
  'occurredAt',payments.utc(clock_timestamp()),'correlationId',p_aggregate,'causationId',p_aggregate::text,'data',p_data);
 INSERT INTO payments.outbox(event_id,aggregate_id,aggregate_version,document,fingerprint) VALUES(target,p_aggregate,1,e,encode(sha256(convert_to(payments.canonical(e),'UTF8')),'hex'));
 RETURN target;
END $$;

-- The person and current unscoped role grants controls reported for this statement.
CREATE FUNCTION payments.actor_grants(p_person uuid) RETURNS text[] LANGUAGE plpgsql STABLE SET search_path=pg_catalog AS $$
DECLARE g jsonb:=nullif(current_setting('bank.actor_grants',true),'')::jsonb;BEGIN
 IF g IS NULL OR p_person IS NULL OR g->>'personId' IS DISTINCT FROM p_person::text OR jsonb_typeof(g->'roles') IS DISTINCT FROM 'array' THEN
  RAISE EXCEPTION 'Current canonical identity required'; END IF;
 RETURN ARRAY(SELECT jsonb_array_elements_text(g->'roles'));
END $$;

-- The staff check controls.require_staff made, from the reported grants.
CREATE FUNCTION payments.require_staff(p_actor jsonb,p_person uuid,p_roles text[]) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog AS $$ BEGIN
 IF p_actor->>'trust' IS DISTINCT FROM 'WORKFORCE' THEN RAISE EXCEPTION 'Current trust context required'; END IF;
 IF NOT (payments.actor_grants(p_person) && p_roles) THEN RAISE EXCEPTION 'Current operations role required'; END IF;
END $$;

-- Signed REJECTED evidence with one of these reasons proves the provider did not execute the instruction.
CREATE FUNCTION payments.nonexecution_reasons() RETURNS text[] LANGUAGE sql IMMUTABLE SET search_path=pg_catalog AS
$$ SELECT ARRAY['PROVIDER_CAPACITY_NOT_EXECUTED','PROVIDER_UNAVAILABLE_NOT_EXECUTED'] $$;

CREATE OR REPLACE FUNCTION payments.route_audit(p_actor jsonb,p_person uuid,p_action text,p_resource text,p_outcome text,p_reason text) RETURNS void
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog AS $$
DECLARE target uuid:=gen_random_uuid();BEGIN
 PERFORM payments.stage_event('audit.recorded',target,jsonb_build_object('auditId',target,'stream','routing','record',
  jsonb_build_object('actorIssuer',coalesce(p_actor->>'issuer','urn:piggybank:worker'),
  'actorSubject',coalesce(p_actor->>'subject','payment-routing'),'actorPersonId',p_person,'representedParty',NULL,'action',p_action,'resource',p_resource,
  'outcome',p_outcome,'policyVersion','routing-v1','reasonCode',p_reason,'correlationId',gen_random_uuid(),'occurredAt',payments.utc(clock_timestamp()))));
END $$;
CREATE OR REPLACE FUNCTION payments.provider_health(p_window interval) RETURNS jsonb LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 WITH d AS (SELECT r.payment_id,r.attempt,r.provider,r.decided_at,
   (SELECT min(x.recorded_at) FROM payments.rail_receipts x WHERE x.payment_id=r.payment_id AND x.route_attempt=r.attempt) first_receipt,
   (SELECT x.document->'body'->>'status' FROM payments.rail_receipts x WHERE x.payment_id=r.payment_id AND x.route_attempt=r.attempt ORDER BY x.provider_version DESC LIMIT 1) status,
   (SELECT x.document->'body'->>'reasonCode' FROM payments.rail_receipts x WHERE x.payment_id=r.payment_id AND x.route_attempt=r.attempt ORDER BY x.provider_version DESC LIMIT 1) reason
  FROM payments.route_decisions r WHERE r.decided_at>clock_timestamp()-p_window)
 SELECT coalesce(jsonb_object_agg(p.provider,jsonb_build_object(
   'decisions',(SELECT count(*) FROM d WHERE d.provider=p.provider),
   'settled',(SELECT count(*) FROM d WHERE d.provider=p.provider AND d.status='SETTLED'),
   'nonExecuted',(SELECT count(*) FROM d WHERE d.provider=p.provider AND d.status='REJECTED' AND d.reason=ANY(payments.nonexecution_reasons())),
   'rejected',(SELECT count(*) FROM d WHERE d.provider=p.provider AND d.status='REJECTED'),
   'unknown',(SELECT count(*) FROM d WHERE d.provider=p.provider AND d.status IS NULL AND d.decided_at<clock_timestamp()-interval '2 minutes'),
   'avgAckMs',(SELECT round(avg(extract(epoch FROM d.first_receipt-d.decided_at)*1000)) FROM d WHERE d.provider=p.provider AND d.first_receipt IS NOT NULL))),'{}'::jsonb)
 FROM (VALUES('SYNTHETIC_RAIL'),('SYNTHETIC_RAIL_B')) p(provider) $$;
CREATE OR REPLACE FUNCTION payments.route_fallback_allowed(p_payment uuid,p_reason text,p_attempt integer) RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$
 SELECT coalesce((SELECT p_reason=ANY(payments.nonexecution_reasons()) AND p.document->'fallbackReasons' ? p_reason AND p_attempt<(p.document->>'maxAttempts')::integer
   FROM payments.route_decisions r JOIN payments.route_policies p ON p.version=r.policy_version WHERE r.payment_id=p_payment AND r.attempt=1),
  -- Legacy instructions without a recorded decision follow the active policy.
  (SELECT p_reason=ANY(payments.nonexecution_reasons()) AND p.document->'fallbackReasons' ? p_reason AND p_attempt<(p.document->>'maxAttempts')::integer
   FROM payments.route_policy_head h JOIN payments.route_policies p ON p.version=h.active_version)) $$;
CREATE OR REPLACE FUNCTION payments.valid_route_policy(p_document jsonb) RETURNS boolean LANGUAGE sql IMMUTABLE SET search_path=pg_catalog AS $$
 SELECT jsonb_typeof(p_document)='object'
  AND NOT EXISTS(SELECT 1 FROM jsonb_object_keys(p_document) k WHERE k NOT IN ('strategy','providers','fallbackReasons','maxAttempts','health','feesMinor','promotionMinDecisions'))
  AND p_document->>'strategy' IN ('PRIMARY_FALLBACK','HEALTH_WEIGHTED')
  AND jsonb_typeof(p_document->'providers')='array' AND jsonb_array_length(p_document->'providers') BETWEEN 1 AND 2
  AND NOT EXISTS(SELECT 1 FROM jsonb_array_elements_text(p_document->'providers') x WHERE x NOT IN ('SYNTHETIC_RAIL','SYNTHETIC_RAIL_B'))
  AND (SELECT count(DISTINCT x) FROM jsonb_array_elements_text(p_document->'providers') x)=jsonb_array_length(p_document->'providers')
  AND jsonb_typeof(p_document->'fallbackReasons')='array'
  AND NOT EXISTS(SELECT 1 FROM jsonb_array_elements_text(p_document->'fallbackReasons') x WHERE NOT x=ANY(payments.nonexecution_reasons()))
  AND jsonb_typeof(p_document->'maxAttempts')='number' AND (p_document->>'maxAttempts')::integer BETWEEN 1 AND jsonb_array_length(p_document->'providers')
  AND jsonb_typeof(p_document->'health')='object' AND NOT EXISTS(SELECT 1 FROM jsonb_object_keys(p_document->'health') k WHERE k NOT IN ('windowMinutes','minSamples','maxUnknownRate','maxNonexecutionRate'))
  AND (p_document->'health'->>'windowMinutes')::integer BETWEEN 5 AND 1440 AND (p_document->'health'->>'minSamples')::integer BETWEEN 1 AND 1000
  AND (p_document->'health'->>'maxUnknownRate')::numeric BETWEEN 0 AND 1 AND (p_document->'health'->>'maxNonexecutionRate')::numeric BETWEEN 0 AND 1
  AND jsonb_typeof(p_document->'feesMinor')='object' AND NOT EXISTS(SELECT 1 FROM jsonb_each(p_document->'feesMinor') f WHERE f.key NOT IN ('SYNTHETIC_RAIL','SYNTHETIC_RAIL_B') OR jsonb_typeof(f.value)<>'number' OR (f.value#>>'{}')::numeric<0)
  AND (p_document->>'promotionMinDecisions')::integer BETWEEN 1 AND 10000 $$;
CREATE OR REPLACE FUNCTION payments.propose_route_change(p_actor jsonb,p_person uuid,p_document jsonb,p_version integer,p_mode text) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog AS $$
DECLARE v integer:=p_version;target uuid:=gen_random_uuid();BEGIN
 PERFORM payments.require_staff(p_actor,p_person,ARRAY['payment_operator']);
 IF p_mode NOT IN ('ACTIVE','SHADOW','SHADOW_OFF') THEN RAISE EXCEPTION 'Unknown routing mode' USING ERRCODE='22023'; END IF;
 PERFORM pg_advisory_xact_lock(hashtext('payments.route_policy'));
 IF p_document IS NOT NULL THEN
  IF p_version IS NOT NULL OR NOT payments.valid_route_policy(p_document) THEN RAISE EXCEPTION 'Invalid routing policy document' USING ERRCODE='22023'; END IF;
  v:=(SELECT max(version)+1 FROM payments.route_policies);
  INSERT INTO payments.route_policies VALUES(v,p_document,encode(sha256(convert_to(p_document::text,'UTF8')),'hex'),p_actor,p_person);
 ELSIF NOT EXISTS(SELECT 1 FROM payments.route_policies WHERE version=v) THEN RAISE EXCEPTION 'Routing policy unavailable' USING ERRCODE='P0002';
 END IF;
 INSERT INTO payments.route_policy_changes VALUES(target,v,p_mode,payments.route_shadow_report(v),p_actor,p_person);
 PERFORM payments.route_audit(p_actor,p_person,'routing.change-proposed',target::text,'RECORDED',p_mode);
 RETURN jsonb_build_object('changeId',target,'version',v,'mode',p_mode);
END $$;
CREATE OR REPLACE FUNCTION payments.decide_route_change(p_actor jsonb,p_person uuid,p_change uuid,p_approve boolean) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog AS $$
DECLARE c payments.route_policy_changes;h payments.route_policy_head;d jsonb;shadow jsonb;was_active boolean;BEGIN
 PERFORM payments.require_staff(p_actor,p_person,ARRAY['payment_approver']);
 PERFORM pg_advisory_xact_lock(hashtext('payments.route_policy'));
 SELECT * INTO c FROM payments.route_policy_changes WHERE id=p_change;IF NOT FOUND THEN RAISE EXCEPTION 'Change unavailable' USING ERRCODE='P0002'; END IF;
 IF EXISTS(SELECT 1 FROM payments.route_policy_decisions WHERE change_id=p_change) THEN RAISE EXCEPTION 'Change already decided'; END IF;
 IF c.proposed_person=p_person THEN RAISE EXCEPTION 'Independent approver required'; END IF;
 SELECT * INTO STRICT h FROM payments.route_policy_head FOR UPDATE;
 IF NOT p_approve THEN
  INSERT INTO payments.route_policy_decisions VALUES(p_change,'REJECTED',NULL,p_actor,p_person);
  PERFORM payments.route_audit(p_actor,p_person,'routing.change-decided',p_change::text,'REJECTED','APPROVER_REJECTED');
  RETURN jsonb_build_object('changeId',p_change,'outcome','REJECTED');
 END IF;
 IF c.mode='ACTIVE' THEN
  SELECT document INTO STRICT d FROM payments.route_policies WHERE version=c.version;
  was_active:=c.version=1 OR EXISTS(SELECT 1 FROM payments.route_policy_changes x JOIN payments.route_policy_decisions y ON y.change_id=x.id
   WHERE x.version=c.version AND x.mode='ACTIVE' AND y.outcome='APPLIED');
  shadow:=payments.route_shadow_report(c.version);
  IF NOT was_active AND (shadow->>'decisions')::integer<(d->>'promotionMinDecisions')::integer THEN
   RAISE EXCEPTION 'Shadow evaluation required: % of % decisions',shadow->>'decisions',d->>'promotionMinDecisions';
  END IF;
  UPDATE payments.route_policy_head SET active_version=c.version,shadow_version=CASE WHEN shadow_version=c.version THEN NULL ELSE shadow_version END,revision=revision+1,updated_at=clock_timestamp();
 ELSIF c.mode='SHADOW' THEN
  IF c.version=h.active_version THEN RAISE EXCEPTION 'The active version cannot also be the shadow'; END IF;
  UPDATE payments.route_policy_head SET shadow_version=c.version,revision=revision+1,updated_at=clock_timestamp();
 ELSE
  UPDATE payments.route_policy_head SET shadow_version=NULL,revision=revision+1,updated_at=clock_timestamp();
 END IF;
 INSERT INTO payments.route_policy_decisions VALUES(p_change,'APPLIED',(SELECT revision FROM payments.route_policy_head),p_actor,p_person);
 PERFORM payments.route_audit(p_actor,p_person,'routing.change-decided',p_change::text,'APPLIED',c.mode);
 RETURN jsonb_build_object('changeId',p_change,'outcome','APPLIED','head',(SELECT to_jsonb(x) FROM payments.route_policy_head x));
END $$;
CREATE OR REPLACE FUNCTION payments.routing_view(p_actor jsonb,p_person uuid) RETURNS jsonb LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog AS $$
DECLARE h payments.route_policy_head;BEGIN
 PERFORM payments.require_staff(p_actor,p_person,ARRAY['payment_operator','payment_approver','payment_inquiry']);
 SELECT * INTO STRICT h FROM payments.route_policy_head;
 RETURN jsonb_build_object('head',jsonb_build_object('activeVersion',h.active_version,'shadowVersion',h.shadow_version,'revision',h.revision),
  'policies',(SELECT jsonb_agg(jsonb_build_object('version',version,'document',document,'digest',digest,'proposedBy',proposed_by->>'subject') ORDER BY version DESC) FROM payments.route_policies),
  'changes',(SELECT coalesce(jsonb_agg(jsonb_build_object('id',c.id,'version',c.version,'mode',c.mode,'proposedBy',c.proposed_by->>'subject','proposedPerson',c.proposed_person,
    'outcome',d.outcome,'decidedBy',d.decided_by->>'subject','evidence',c.evidence,'createdAt',c.created_at) ORDER BY c.created_at DESC),'[]'::jsonb)
    FROM payments.route_policy_changes c LEFT JOIN payments.route_policy_decisions d ON d.change_id=c.id),
  'health',payments.provider_health(interval '60 minutes'),
  'shadow',CASE WHEN h.shadow_version IS NULL THEN NULL ELSE payments.route_shadow_report(h.shadow_version) END,
  'decisions',(SELECT coalesce(jsonb_agg(x ORDER BY x->>'decidedAt' DESC),'[]'::jsonb) FROM (SELECT jsonb_build_object('paymentId',payment_id,'attempt',attempt,'provider',provider,
    'policyVersion',policy_version,'strategy',strategy,'rule',reason->>'rule','shadowVersion',shadow_version,'shadowProvider',shadow_provider,'decidedAt',decided_at) x
    FROM payments.route_decisions ORDER BY decided_at DESC LIMIT 20) r));
END $$;

REVOKE ALL ON FUNCTION payments.canonical(jsonb),payments.utc(timestamptz),payments.stage_event(text,uuid,jsonb),payments.actor_grants(uuid),
 payments.require_staff(jsonb,uuid,text[]),payments.nonexecution_reasons() FROM PUBLIC;
