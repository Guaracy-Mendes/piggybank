-- P5 step 5C (ADR 0003): data's own projections of identities and contacts.
--
-- data related a party to a person by joining core.parties to controls.person_links on (issuer, subject), and read
-- core.contacts for notice recipients. It now keeps three projections of its own and joins those in the same way:
--  * data.identity_parties: from core's customer.created (which now carries the issuer and subject);
--  * data.identity_people: from controls' new person.linked event. A trigger stages it for every inserted link, and
--    links are never updated or deleted;
--  * data.party_contacts: the masked recipient only, from core's profile.changed and the ledger's contact read
--    (GET /internal/v1/ledger/parties/{id}/contact).
-- The migration backfills all three. A notice queued before data has seen a new contact goes to the in-app inbox,
-- as for a person without a verified contact.

CREATE TABLE data.identity_parties(issuer text NOT NULL,subject text NOT NULL,party_id uuid NOT NULL UNIQUE,recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),PRIMARY KEY(issuer,subject));
CREATE TABLE data.identity_people(issuer text NOT NULL,subject text NOT NULL,person_id uuid NOT NULL,recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),PRIMARY KEY(issuer,subject));
CREATE INDEX identity_people_person ON data.identity_people(person_id);
CREATE TABLE data.party_contacts(party_id uuid PRIMARY KEY,recipient text NOT NULL,version bigint NOT NULL,recorded_at timestamptz NOT NULL DEFAULT clock_timestamp());
CREATE VIEW data.party_people AS SELECT p.party_id,l.person_id FROM data.identity_parties p JOIN data.identity_people l ON l.issuer=p.issuer AND l.subject=p.subject;
REVOKE ALL ON data.identity_parties,data.identity_people,data.party_contacts,data.party_people FROM bank_data;
GRANT SELECT ON data.identity_parties,data.identity_people,data.party_contacts,data.party_people TO bank_data;

INSERT INTO data.identity_parties(issuer,subject,party_id) SELECT issuer,subject,id FROM core.parties ON CONFLICT DO NOTHING;
INSERT INTO data.identity_people(issuer,subject,person_id) SELECT issuer,subject,person_id FROM controls.person_links ON CONFLICT DO NOTHING;
INSERT INTO data.party_contacts(party_id,recipient,version) SELECT party_id,data.masked_email(email),version FROM core.contacts ON CONFLICT DO NOTHING;

-- Idempotent recorders for data's consumers (an identity never moves to another party or person).
CREATE FUNCTION data.record_identity_party(p_issuer text,p_subject text,p_party uuid) RETURNS void
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$ BEGIN
 IF coalesce(length(p_issuer),0)=0 OR coalesce(length(p_subject),0)=0 OR p_party IS NULL THEN RAISE EXCEPTION 'Invalid party identity' USING ERRCODE='22023'; END IF;
 INSERT INTO data.identity_parties(issuer,subject,party_id) VALUES(p_issuer,p_subject,p_party) ON CONFLICT DO NOTHING;
 IF NOT EXISTS(SELECT 1 FROM data.identity_parties WHERE issuer=p_issuer AND subject=p_subject AND party_id=p_party) THEN RAISE EXCEPTION 'Party identity conflict' USING ERRCODE='23505'; END IF;
END $$;
CREATE FUNCTION data.record_identity_person(p_issuer text,p_subject text,p_person uuid) RETURNS void
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$ BEGIN
 IF coalesce(length(p_issuer),0)=0 OR coalesce(length(p_subject),0)=0 OR p_person IS NULL THEN RAISE EXCEPTION 'Invalid person link' USING ERRCODE='22023'; END IF;
 INSERT INTO data.identity_people(issuer,subject,person_id) VALUES(p_issuer,p_subject,p_person) ON CONFLICT DO NOTHING;
 IF NOT EXISTS(SELECT 1 FROM data.identity_people WHERE issuer=p_issuer AND subject=p_subject AND person_id=p_person) THEN RAISE EXCEPTION 'Person link conflict' USING ERRCODE='23505'; END IF;
END $$;
-- Keeps the newest contact version; an older or repeated fact changes nothing.
CREATE FUNCTION data.record_contact(p_party uuid,p_email text,p_version bigint) RETURNS void
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$ BEGIN
 IF p_party IS NULL OR coalesce(length(p_email),0)=0 OR p_version IS NULL THEN RAISE EXCEPTION 'Invalid contact fact' USING ERRCODE='22023'; END IF;
 INSERT INTO data.party_contacts(party_id,recipient,version) VALUES(p_party,data.masked_email(p_email),p_version)
 ON CONFLICT(party_id) DO UPDATE SET recipient=EXCLUDED.recipient,version=EXCLUDED.version,recorded_at=clock_timestamp() WHERE data.party_contacts.version<EXCLUDED.version;
END $$;

-- controls: every new identity link is announced once (aggregate = the link, version 1).
CREATE FUNCTION controls.person_linked() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
DECLARE e jsonb;target uuid:=gen_random_uuid();link uuid:=md5(NEW.issuer||E'\n'||NEW.subject)::uuid;BEGIN
 e:=jsonb_build_object('eventId',target,'eventType','person.linked','schemaVersion',1,'producer','controls','aggregateId',link,'aggregateVersion',1,
  'occurredAt',controls.utc_text(clock_timestamp()),'correlationId',NEW.person_id,'causationId',link::text,
  'data',jsonb_build_object('issuer',NEW.issuer,'subject',NEW.subject,'personId',NEW.person_id));
 INSERT INTO controls.outbox(event_id,aggregate_id,aggregate_version,document,fingerprint) VALUES(target,link,1,e,encode(sha256(convert_to(controls.canonical(e),'UTF8')),'hex'));
 RETURN NEW;
END $$;
CREATE TRIGGER person_linked AFTER INSERT ON controls.person_links FOR EACH ROW EXECUTE FUNCTION controls.person_linked();

CREATE OR REPLACE FUNCTION data.person_party(p_person uuid) RETURNS uuid LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS
$$ SELECT pp.party_id FROM data.party_people pp WHERE pp.person_id=p_person ORDER BY pp.party_id LIMIT 1 $$;

CREATE OR REPLACE FUNCTION data.queue_notification(p_key text,p_person uuid,p_purpose text,p_template text,p_params jsonb,p_source uuid) RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
DECLARE contact text;enabled boolean:=data.purpose_enabled(p_person,p_purpose);made uuid;BEGIN
 SELECT recipient INTO contact FROM data.party_contacts WHERE party_id=data.person_party(p_person);
 INSERT INTO data.notifications(id,dedupe_key,person_id,purpose,template,params,source_ref,channel,recipient,state,suppression_reason,next_attempt_at)
 VALUES(gen_random_uuid(),p_key,p_person,p_purpose,p_template,p_params,p_source,CASE WHEN contact IS NULL THEN 'IN_APP' ELSE 'SYNTHETIC_EMAIL' END,
  CASE WHEN contact IS NULL THEN 'in-app inbox' ELSE contact END,CASE WHEN enabled THEN 'PENDING' ELSE 'SUPPRESSED' END,
  CASE WHEN enabled THEN NULL ELSE 'PURPOSE_PREFERENCE_DISABLED' END,CASE WHEN enabled THEN clock_timestamp() ELSE NULL END)
 ON CONFLICT(dedupe_key) DO NOTHING RETURNING id INTO made;
 RETURN made IS NOT NULL;
END $$;

CREATE OR REPLACE FUNCTION analytics.marketing_permitted(p_party uuid) RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS
$$ SELECT coalesce(bool_and(coalesce(data.purpose_enabled(l.person_id,'MARKETING'),false)),false) FROM data.party_people l WHERE l.party_id=p_party $$;

CREATE OR REPLACE FUNCTION analytics.party_restricted(p_party uuid,p_at timestamptz) RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS
$$ SELECT EXISTS(SELECT 1 FROM data.party_people l
  JOIN data.processing_restrictions r ON r.person_id=l.person_id WHERE l.party_id=p_party AND r.purpose='ANALYTICS' AND r.applied_at<=p_at) $$;

CREATE OR REPLACE FUNCTION analytics.restricted(p_party uuid,p_purpose text) RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS
$$ SELECT EXISTS(SELECT 1 FROM data.party_people l
  JOIN data.processing_restrictions r ON r.person_id=l.person_id WHERE l.party_id=p_party AND r.purpose=p_purpose) $$;

CREATE OR REPLACE FUNCTION analytics.customer_insights(p_actor jsonb,p_person uuid) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,analytics AS $$
DECLARE permitted boolean;BEGIN
 PERFORM data.require_customer(p_actor,p_person);
 permitted:=coalesce(data.purpose_enabled(p_person,'MARKETING'),false);
 RETURN jsonb_build_object('marketingPermitted',permitted,
  'insights',(SELECT coalesce(jsonb_agg(jsonb_build_object('id',i.id,'source',i.source,'purpose',i.purpose,'title',i.title,'body',i.body,'actionRoute',i.action_route,
    'why',CASE WHEN i.source='PARTNER' THEN 'A partner you allowed marketing from suggested this ('||(i.provenance->>'partner')||').'
      WHEN i.purpose='MARKETING' THEN 'You allow product suggestions, and your recent account activity matched rule '||i.code||' v'||i.version||'.'
      ELSE 'Service notice: your account activity matched rule '||i.code||' v'||i.version||'.' END,
    'createdAt',analytics.utc(i.created_at)) ORDER BY i.created_at DESC),'[]'::jsonb)
   FROM analytics.insights i WHERE i.party_id IN (SELECT l.party_id FROM data.party_people l WHERE l.person_id=p_person)
    AND NOT EXISTS(SELECT 1 FROM analytics.insight_dismissals d WHERE d.insight_id=i.id)
    AND (i.purpose='SERVICE_OUTREACH' OR permitted)));
END $$;

CREATE OR REPLACE FUNCTION analytics.dismiss_insight(p_actor jsonb,p_person uuid,p_insight uuid) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,analytics AS $$
BEGIN
 PERFORM data.require_customer(p_actor,p_person);
 IF NOT EXISTS(SELECT 1 FROM analytics.insights i JOIN data.party_people l ON l.party_id=i.party_id
  WHERE i.id=p_insight AND l.person_id=p_person) THEN RAISE EXCEPTION 'Insight unavailable' USING ERRCODE='P0002'; END IF;
 INSERT INTO analytics.insight_dismissals VALUES(p_insight,p_actor) ON CONFLICT DO NOTHING;
 RETURN analytics.customer_insights(p_actor,p_person);
END $$;

REVOKE ALL ON FUNCTION data.record_identity_party(text,text,uuid),data.record_identity_person(text,text,uuid),data.record_contact(uuid,text,bigint),controls.person_linked() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION data.record_identity_party(text,text,uuid),data.record_identity_person(text,text,uuid),data.record_contact(uuid,text,bigint) TO bank_data;
