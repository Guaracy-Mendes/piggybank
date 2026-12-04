-- P5 step 5D (ADR 0003): data's notices come from events, not from other services' tables.
--
-- data.derive_notifications polled documents' statements and data-request outcomes, core's journal and account
-- relationships, and core's developer tokens. Instead:
--  * documents announces each new statement version (statement.published) and each decided data request
--    (data-request.completed); core announces each new developer token (consumer-token.created). Triggers stage the
--    events in the owners' outboxes, so every way of inserting those rows is covered. data queues the notices from
--    them exactly once (queue data-notices-v1 for documents; data's core consumer for core);
--  * payment notices come from data's own projections: transaction_views carries the posting kind and amount, and
--    account_views the owning party. The ledger writes exactly one owner per account, the account's party, at opening
--    (core.stage_account) and never revokes it, so the owner is the same person the journal join found.
-- The migration queues, once, what the old poll would still have found: statements, decided requests and tokens from
-- the last 7 days that have no notice yet.

-- ===================== owners' announcements =====================

CREATE FUNCTION documents.statement_published() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE e jsonb;target uuid:=gen_random_uuid();BEGIN
 e:=jsonb_build_object('eventId',target,'eventType','statement.published','schemaVersion',1,'producer','documents','aggregateId',NEW.id,'aggregateVersion',1,
  'occurredAt',documents.utc_text(clock_timestamp()),'correlationId',NEW.account_id,'causationId',NEW.id::text,
  'data',jsonb_build_object('versionId',NEW.id,'accountId',NEW.account_id,'periodStart',to_char(NEW.period_start,'YYYY-MM-DD'),'version',NEW.version,'owners',to_jsonb(NEW.owners)));
 INSERT INTO documents.outbox(event_id,aggregate_id,aggregate_version,document,fingerprint) VALUES(target,NEW.id,1,e,encode(sha256(convert_to(documents.canonical(e),'UTF8')),'hex'));
 RETURN NEW;
END $$;
CREATE TRIGGER statement_published AFTER INSERT ON documents.statement_versions FOR EACH ROW EXECUTE FUNCTION documents.statement_published();

-- The request is already the aggregate of data-request.restricted; the completion is its own aggregate.
CREATE FUNCTION documents.data_request_completed() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE r documents.data_requests;e jsonb;target uuid:=gen_random_uuid();aggregate uuid:=md5('data-request.completed:'||NEW.request_id)::uuid;BEGIN
 SELECT * INTO STRICT r FROM documents.data_requests WHERE id=NEW.request_id;
 e:=jsonb_build_object('eventId',target,'eventType','data-request.completed','schemaVersion',1,'producer','documents','aggregateId',aggregate,'aggregateVersion',1,
  'occurredAt',documents.utc_text(clock_timestamp()),'correlationId',r.id,'causationId',r.id::text,
  'data',jsonb_build_object('requestId',r.id,'personId',r.person_id,'kind',r.kind,'outcome',NEW.outcome));
 INSERT INTO documents.outbox(event_id,aggregate_id,aggregate_version,document,fingerprint) VALUES(target,aggregate,1,e,encode(sha256(convert_to(documents.canonical(e),'UTF8')),'hex'));
 RETURN NEW;
END $$;
CREATE TRIGGER data_request_completed AFTER INSERT ON documents.data_request_outcomes FOR EACH ROW EXECUTE FUNCTION documents.data_request_completed();

CREATE FUNCTION core.consumer_token_created() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE e jsonb;target uuid:=gen_random_uuid();BEGIN
 e:=jsonb_build_object('eventId',target,'eventType','consumer-token.created','schemaVersion',1,'producer','core','aggregateId',NEW.id,'aggregateVersion',1,
  'occurredAt',to_char(clock_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),'correlationId',NEW.id,'causationId',NEW.id::text,
  'data',jsonb_build_object('tokenId',NEW.id,'personId',NEW.person_id));
 INSERT INTO core.outbox(event_id,aggregate_id,aggregate_version,document,fingerprint) VALUES(target,NEW.id,1,e,encode(sha256(convert_to(core.periodic_policy_canonical(e),'UTF8')),'hex'));
 RETURN NEW;
END $$;
CREATE TRIGGER consumer_token_created AFTER INSERT ON core.consumer_tokens FOR EACH ROW EXECUTE FUNCTION core.consumer_token_created();

-- ===================== data's side =====================

-- One STATEMENT_READY notice per owner, as the poll queued them.
CREATE FUNCTION data.statement_published(p_version uuid,p_account uuid,p_period date,p_owners uuid[]) RETURNS integer
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
DECLARE owner uuid;made integer:=0;BEGIN
 IF p_version IS NULL OR p_account IS NULL OR p_period IS NULL OR coalesce(cardinality(p_owners),0)=0 THEN RAISE EXCEPTION 'Invalid statement fact' USING ERRCODE='22023'; END IF;
 FOREACH owner IN ARRAY p_owners LOOP
  IF data.queue_notification('STATEMENT_READY:'||p_version||':'||owner,owner,'SERVICE','STATEMENT_READY',
   jsonb_build_object('month',to_char(p_period,'FMMonth YYYY'),'accountEnding',right(p_account::text,4)),p_version) THEN made:=made+1; END IF;
 END LOOP;
 RETURN made;
END $$;
CREATE FUNCTION data.data_request_completed(p_request uuid,p_person uuid,p_kind text) RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$ BEGIN
 IF p_request IS NULL OR p_person IS NULL OR coalesce(length(p_kind),0)=0 THEN RAISE EXCEPTION 'Invalid data request fact' USING ERRCODE='22023'; END IF;
 RETURN data.queue_notification('DATA_REQUEST:'||p_request,p_person,'SERVICE','DATA_REQUEST_COMPLETED',jsonb_build_object('kind',p_kind),p_request);
END $$;
CREATE FUNCTION data.consumer_token_created(p_token uuid,p_person uuid) RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$ BEGIN
 IF p_token IS NULL OR p_person IS NULL THEN RAISE EXCEPTION 'Invalid token fact' USING ERRCODE='22023'; END IF;
 RETURN data.queue_notification('TOKEN:'||p_token,p_person,'SECURITY','DEVELOPER_TOKEN_CREATED','{}'::jsonb,p_token);
END $$;

-- What is still polled reads only data's own projections: outgoing payments.
CREATE OR REPLACE FUNCTION data.derive_notifications(p_limit integer) RETURNS integer
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
DECLARE x record;made integer:=0;BEGIN
 IF p_limit NOT BETWEEN 1 AND 1000 THEN RAISE EXCEPTION 'Bounded notification derivation required'; END IF;
 FOR x IN SELECT t.batch_id,t.account_id,a.party_id AS person_id FROM data.transaction_views t JOIN data.account_views a ON a.account_id=t.account_id
  WHERE t.recorded_at>clock_timestamp()-interval '7 days' AND t.document->>'postingKind' IN ('INTERNAL_PAYMENT','EXTERNAL_PAYMENT')
   AND (t.document->'amount'->>'minorUnits')::numeric<0
   AND NOT EXISTS(SELECT 1 FROM data.notifications n WHERE n.dedupe_key='PAYMENT_SENT:'||t.batch_id||':'||t.account_id||':'||a.party_id) ORDER BY t.recorded_at LIMIT p_limit LOOP
  IF data.queue_notification('PAYMENT_SENT:'||x.batch_id||':'||x.account_id||':'||x.person_id,x.person_id,'ACTIVITY','PAYMENT_SENT',jsonb_build_object('accountEnding',right(x.account_id::text,4)),x.batch_id) THEN made:=made+1; END IF;
 END LOOP;
 RETURN made;
END $$;

REVOKE ALL ON FUNCTION documents.statement_published(),documents.data_request_completed(),core.consumer_token_created(),
 data.statement_published(uuid,uuid,date,uuid[]),data.data_request_completed(uuid,uuid,text),data.consumer_token_created(uuid,uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION data.statement_published(uuid,uuid,date,uuid[]),data.data_request_completed(uuid,uuid,text),data.consumer_token_created(uuid,uuid) TO bank_data;

-- ===================== one-time catch-up =====================

DO $$ DECLARE x record;BEGIN
 FOR x IN SELECT v.id,v.account_id,v.period_start,v.owners FROM documents.statement_versions v WHERE v.created_at>clock_timestamp()-interval '7 days' LOOP
  PERFORM data.statement_published(x.id,x.account_id,x.period_start,x.owners);
 END LOOP;
 FOR x IN SELECT r.id,r.person_id,r.kind FROM documents.data_request_outcomes o JOIN documents.data_requests r ON r.id=o.request_id WHERE o.processed_at>clock_timestamp()-interval '7 days' LOOP
  PERFORM data.data_request_completed(x.id,x.person_id,x.kind);
 END LOOP;
 FOR x IN SELECT k.id,k.person_id FROM core.consumer_tokens k WHERE k.created_at>clock_timestamp()-interval '7 days' LOOP
  PERFORM data.consumer_token_created(x.id,x.person_id);
 END LOOP;
END $$;
