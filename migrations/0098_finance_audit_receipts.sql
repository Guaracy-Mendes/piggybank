-- P5 step 7B (ADR 0003): finance verifies audit receipts and liquidity executions from facts, not other owners' tables.
--
-- Finance's audit relay confirmed delivery by reading controls.audit_events, and its receipts were re-verified against
-- that table. Instead:
--  * the finance service asks controls for the event (`GET /internal/v1/controls/audit-events/{id}`, or in process)
--    and passes it in: finance.confirm_audit_delivery(id, event) checks the event is the finance stream's, carries
--    exactly the pending record, and that its digest is the hash-chain digest of its previous digest, sequence and
--    payload; it then records the receipt and the chain link (finance.audit_receipt_links);
--  * a receipt is re-verified from finance's own copy: the stored digest must still be the chain digest of the stored
--    link, sequence and the pending record. Existing receipts' links were copied from controls once;
--  * a liquidity execution is recorded from the ledger's receipt for it (executionId, batchId, detailsDigest), which
--    the finance service gets back from the ledger when it books the action.

CREATE FUNCTION finance.reject_mutation() RETURNS trigger LANGUAGE plpgsql SET search_path=pg_catalog AS $$
BEGIN RAISE EXCEPTION 'Immutable finance record'; END $$;

CREATE TABLE finance.audit_receipt_links(audit_id uuid PRIMARY KEY REFERENCES finance.audit_delivery_receipts,
 previous_digest text NOT NULL CHECK(previous_digest ~ '^[0-9a-f]{64}$' OR previous_digest=repeat('0',64)),recorded_at timestamptz NOT NULL DEFAULT clock_timestamp());
CREATE TRIGGER immutable_audit_receipt_links BEFORE UPDATE OR DELETE OR TRUNCATE ON finance.audit_receipt_links FOR EACH STATEMENT EXECUTE FUNCTION finance.reject_mutation();
GRANT SELECT ON finance.audit_receipt_links TO bank_finance;

INSERT INTO finance.audit_receipt_links(audit_id,previous_digest)
 SELECT r.audit_id,e.previous_digest FROM finance.audit_delivery_receipts r JOIN controls.audit_events e ON e.id=r.audit_id ON CONFLICT DO NOTHING;

-- The chain digest controls computes for an event.
CREATE FUNCTION finance.audit_chain_digest(p_previous text,p_sequence bigint,p_payload jsonb) RETURNS text LANGUAGE sql IMMUTABLE SET search_path=pg_catalog AS $$
 SELECT encode(sha256(convert_to(p_previous||E'\n'||p_sequence::text||E'\n'||p_payload::text,'UTF8')),'hex') $$;

-- Whether audit p_id's receipt still verifies from finance's own copy.
CREATE FUNCTION finance.audit_receipt_verified(p_id uuid) RETURNS boolean LANGUAGE sql STABLE SET search_path=pg_catalog AS $$
 SELECT EXISTS(SELECT 1 FROM finance.audit_pending p JOIN finance.audit_delivery_receipts r ON r.audit_id=p.id JOIN finance.audit_receipt_links l ON l.audit_id=p.id
  WHERE p.id=p_id AND r.controls_digest=finance.audit_chain_digest(l.previous_digest,r.controls_sequence,p.record)) $$;

CREATE OR REPLACE FUNCTION finance.audit_delivery_receipt(p_id uuid) RETURNS jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,finance AS $$
DECLARE p finance.audit_pending; r finance.audit_delivery_receipts;
BEGIN
 SELECT * INTO STRICT p FROM finance.audit_pending WHERE id=p_id;
 SELECT * INTO r FROM finance.audit_delivery_receipts WHERE audit_id=p_id;
 IF NOT FOUND THEN
  IF p.delivered_at IS NOT NULL THEN RAISE EXCEPTION 'Finance audit acknowledgment lacks native receipt'; END IF;
  RETURN NULL;
 END IF;
 IF p.delivered_at IS NULL OR NOT finance.audit_receipt_verified(p_id) THEN RAISE EXCEPTION 'Finance audit native receipt integrity conflict'; END IF;
 RETURN jsonb_build_object('auditId',r.audit_id,'controlsDigest',r.controls_digest,'controlsSequence',r.controls_sequence::text,'confirmedAt',r.confirmed_at,'origin',r.origin);
END $$;

-- p_event: controls' event {id, stream, payload, previousDigest, sequence, digest}, or NULL when controls has none.
CREATE FUNCTION finance.confirm_audit_delivery(p_id uuid,p_event jsonb) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,finance AS $$
DECLARE p finance.audit_pending;seq bigint;BEGIN
 SELECT * INTO STRICT p FROM finance.audit_pending WHERE id=p_id FOR UPDATE;
 IF finance.audit_delivery_receipt(p_id) IS NOT NULL THEN RETURN true; END IF;
 IF p_event IS NULL OR jsonb_typeof(p_event)='null' THEN RETURN false; END IF;
 IF jsonb_typeof(p_event) IS DISTINCT FROM 'object' OR p_event->>'id' IS DISTINCT FROM p_id::text THEN RAISE EXCEPTION 'Invalid audit event facts' USING ERRCODE='22023'; END IF;
 IF p_event->>'stream' IS DISTINCT FROM 'finance' THEN RAISE EXCEPTION 'Finance audit identity conflict'; END IF;
 IF coalesce(p_event->>'digest','') !~ '^[0-9a-f]{64}$' OR p_event->>'previousDigest' IS NULL OR coalesce((p_event->>'sequence')::bigint,0)<1
 THEN RAISE EXCEPTION 'Invalid audit event facts' USING ERRCODE='22023'; END IF;
 seq:=(p_event->>'sequence')::bigint;
 IF p_event->'payload' IS DISTINCT FROM p.record
  OR p_event->>'digest' IS DISTINCT FROM finance.audit_chain_digest(p_event->>'previousDigest',seq,p_event->'payload') THEN RAISE EXCEPTION 'Finance audit identity conflict'; END IF;
 INSERT INTO finance.audit_delivery_receipts(audit_id,controls_digest,controls_sequence,origin) VALUES(p_id,p_event->>'digest',seq,'NATIVE_CONFIRMATION');
 INSERT INTO finance.audit_receipt_links(audit_id,previous_digest) VALUES(p_id,p_event->>'previousDigest');
 UPDATE finance.audit_pending SET delivered_at=clock_timestamp() WHERE id=p_id;
 RETURN true;
END $$;

CREATE OR REPLACE FUNCTION finance.guard_audit_pending() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,finance AS $$
BEGIN
 IF TG_OP='INSERT' THEN
  IF NEW.delivered_at IS NOT NULL THEN RAISE EXCEPTION 'Native audit receipt required before delivery'; END IF;
  RETURN NEW;
 END IF;
 IF TG_OP<>'UPDATE' OR NEW.id<>OLD.id OR NEW.record<>OLD.record OR OLD.delivered_at IS NOT NULL OR NEW.delivered_at IS NULL THEN RAISE EXCEPTION 'Immutable finance audit'; END IF;
 IF NOT finance.audit_receipt_verified(OLD.id) THEN
  RAISE EXCEPTION 'Original native Controls receipt required for Finance audit acknowledgment';
 END IF;
 RETURN NEW;
END $$;

-- p_receipt: the ledger's receipt {executionId, batchId, detailsDigest} for booking action p_action.
CREATE FUNCTION finance.record_liquidity_execution(p_actor jsonb,p_person uuid,p_action uuid,p_receipt jsonb) RETURNS jsonb
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog AS $$
DECLARE b uuid;BEGIN
 PERFORM finance.require_liquidity(p_actor,p_person,ARRAY['finance_adjuster','finance_approver']);
 IF jsonb_typeof(p_receipt) IS DISTINCT FROM 'object' OR p_receipt->>'executionId' IS DISTINCT FROM p_action::text OR p_receipt->>'batchId' IS NULL
  OR NOT EXISTS(SELECT 1 FROM finance.liquidity_actions a WHERE a.id=p_action AND a.digest=p_receipt->>'detailsDigest') THEN RAISE EXCEPTION 'Core receipt required'; END IF;
 b:=(p_receipt->>'batchId')::uuid;
 INSERT INTO finance.liquidity_action_executions VALUES(p_action,b,p_actor,clock_timestamp()) ON CONFLICT(action_id) DO NOTHING;
 IF FOUND THEN PERFORM finance.liquidity_audit(p_actor,p_person,'liquidity.action-executed',p_action::text,'BOOKED','CORE_RECEIPT');
 ELSIF NOT EXISTS(SELECT 1 FROM finance.liquidity_action_executions WHERE action_id=p_action AND batch_id=b) THEN RAISE EXCEPTION 'Liquidity execution receipt conflict'; END IF;
 RETURN jsonb_build_object('actionId',p_action,'batchId',b,'state',finance.action_state(p_action));
END $$;

REVOKE ALL ON FUNCTION finance.reject_mutation(),finance.audit_chain_digest(text,bigint,jsonb),finance.audit_receipt_verified(uuid),
 finance.confirm_audit_delivery(uuid,jsonb),finance.record_liquidity_execution(jsonb,uuid,uuid,jsonb) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION finance.confirm_audit_delivery(uuid,jsonb),finance.record_liquidity_execution(jsonb,uuid,uuid,jsonb) TO bank_finance;

-- ===================== retired signatures =====================

CREATE OR REPLACE FUNCTION finance.confirm_audit_delivery(p_id uuid) RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass controls'' audit event facts (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION finance.record_liquidity_execution(p_actor jsonb,p_person uuid,p_action uuid) RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the ledger''s execution receipt (P5)' USING ERRCODE='0A000'; END $$;
REVOKE ALL ON FUNCTION finance.confirm_audit_delivery(uuid),finance.record_liquidity_execution(jsonb,uuid,uuid) FROM PUBLIC,bank_finance;
