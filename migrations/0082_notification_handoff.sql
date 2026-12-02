-- owner: identity (codes) and simulator (provider mailbox). Microservices P2 (ADR 0003): one-time contact codes are
-- delivered through the notification microservice instead of being written to the simulated mailbox in the issuing
-- transaction. Expand-only: the 0079 functions stay for environments without a notification service.
--  * identity.contact_code_handoff_issue: the 0079 issue rules unchanged (lock, 45 s resend gap, 5 codes per hour,
--    supersession, salted digest), without the direct mailbox write; it returns the status plus the code id, which
--    the caller uses as the notification message id so a re-sent hand-off is delivered once.
--  * simulator.deliver_notification: the provider simulator's email endpoint writes the same synthetic mailbox,
--    idempotently by message id. The code exists in plaintext only in transit and in this simulated mailbox.
CREATE FUNCTION identity.contact_code_handoff_issue(p_issuer text,p_subject text,p_destination text,p_code text) RETURNS jsonb
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,identity AS $$
DECLARE v_open identity.contact_codes;v_recent integer;v_id uuid:=gen_random_uuid();v_now timestamptz:=clock_timestamp();BEGIN
 IF p_code !~ '^[0-9]{6}$' THEN RAISE EXCEPTION 'Invalid code format';END IF;
 PERFORM pg_advisory_xact_lock(hashtextextended('contact-code:'||p_issuer||':'||p_subject,0));
 SELECT * INTO v_open FROM identity.contact_codes WHERE issuer=p_issuer AND subject=p_subject AND consumed_at IS NULL AND superseded_at IS NULL
  ORDER BY created_at DESC LIMIT 1;
 IF FOUND AND v_open.resend_after>v_now THEN RAISE EXCEPTION 'RESEND_TOO_SOON';END IF;
 SELECT count(*) INTO v_recent FROM identity.contact_codes WHERE issuer=p_issuer AND subject=p_subject AND created_at>v_now-interval '1 hour';
 IF v_recent>=5 THEN RAISE EXCEPTION 'TOO_MANY_CODES';END IF;
 UPDATE identity.contact_codes SET superseded_at=v_now WHERE issuer=p_issuer AND subject=p_subject AND consumed_at IS NULL AND superseded_at IS NULL;
 INSERT INTO identity.contact_codes(id,issuer,subject,channel,destination,code_hash,created_at,expires_at,resend_after)
 VALUES(v_id,p_issuer,p_subject,'EMAIL',p_destination,encode(sha256(convert_to(v_id::text||':'||p_code,'UTF8')),'hex'),
  v_now,v_now+interval '10 minutes',v_now+interval '45 seconds');
 RETURN identity.contact_code_status(p_issuer,p_subject)||jsonb_build_object('codeId',v_id);
END $$;

CREATE FUNCTION simulator.deliver_notification(p_message uuid,p_channel text,p_destination text,p_subject text,p_body text) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,simulator AS $$
DECLARE v_inserted integer;BEGIN
 IF p_message IS NULL OR p_channel<>'EMAIL' OR length(p_destination) NOT BETWEEN 3 AND 254
    OR length(coalesce(p_subject,'')) NOT BETWEEN 1 AND 200 OR length(coalesce(p_body,'')) NOT BETWEEN 1 AND 4000 THEN
  RAISE EXCEPTION 'Invalid simulated notification';
 END IF;
 INSERT INTO simulator.contact_outbox(id,channel,destination,subject_line,body)
 VALUES(p_message,p_channel,p_destination,p_subject,p_body) ON CONFLICT(id) DO NOTHING;
 GET DIAGNOSTICS v_inserted=ROW_COUNT;
 RETURN v_inserted=1;
END $$;

REVOKE ALL ON FUNCTION identity.contact_code_handoff_issue(text,text,text,text),
 simulator.deliver_notification(uuid,text,text,text,text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION identity.contact_code_handoff_issue(text,text,text,text) TO bank_identity;
GRANT EXECUTE ON FUNCTION simulator.deliver_notification(uuid,text,text,text,text) TO bank_simulator;
