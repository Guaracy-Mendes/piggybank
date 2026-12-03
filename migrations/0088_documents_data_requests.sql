-- P5 step 4C (ADR 0003): data-subject requests stop crossing schemas.
--
--  * RESTRICTION: documents decides the request and records a `data-request.restricted` event in its own outbox
--    (aggregate = request, version 1). data applies the decision to its own tables exactly once from that event
--    (data.apply_processing_restriction, consumer data-security-v1), instead of documents writing them. The outcome
--    items keep their APPLIED status: the decision is final when documents records it.
--  * EXPORT: each owner reports its own part of a person's data with its own role (<schema>.personal_data(subject)):
--    controls the identity links and the evidence count, the ledger the verified contacts, onboarding the
--    applications, data the preferences and restrictions. The documents service composes them (in process or through
--    the owners' internal APIs) and passes them to documents.personal_data_export, which adds its own acceptances and
--    statements.

-- ===================== owners' parts =====================

-- subject: {"personId": uuid}. Returns the person's identity links and how much identity evidence controls keeps.
CREATE FUNCTION controls.personal_data(p_subject jsonb) RETURNS jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
DECLARE person uuid:=(p_subject->>'personId')::uuid;BEGIN
 IF person IS NULL THEN RAISE EXCEPTION 'Person required' USING ERRCODE='22023'; END IF;
 RETURN jsonb_build_object(
  'links',coalesce((SELECT jsonb_agg(jsonb_build_object('issuer',issuer,'subject',subject) ORDER BY issuer,subject) FROM controls.person_links WHERE person_id=person),'[]'::jsonb),
  'identityEvidenceCount',(SELECT count(*) FROM controls.evidence_objects e JOIN controls.person_links l ON l.issuer=e.owner_issuer AND l.subject=e.owner_subject WHERE l.person_id=person));
END $$;

-- subject: {"personId": uuid, "links": [{issuer, subject}]} (the links controls reported).
CREATE FUNCTION core.personal_data(p_subject jsonb) RETURNS jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,core AS $$
BEGIN
 IF jsonb_typeof(p_subject->'links')<>'array' THEN RAISE EXCEPTION 'Identity links required' USING ERRCODE='22023'; END IF;
 RETURN jsonb_build_object('contacts',coalesce((SELECT jsonb_agg(jsonb_build_object('email',c.email,'version',c.version,
   'verifiedAt',to_char(c.verified_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"')) ORDER BY c.verified_at)
  FROM core.contacts c JOIN core.parties p ON p.id=c.party_id
  JOIN jsonb_array_elements(p_subject->'links') l ON l->>'issuer'=p.issuer AND l->>'subject'=p.subject),'[]'::jsonb));
END $$;

CREATE FUNCTION journeys.personal_data(p_subject jsonb) RETURNS jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,journeys AS $$
BEGIN
 IF jsonb_typeof(p_subject->'links')<>'array' THEN RAISE EXCEPTION 'Identity links required' USING ERRCODE='22023'; END IF;
 RETURN jsonb_build_object('applications',coalesce((SELECT jsonb_agg(jsonb_build_object('id',a.id,'state',a.state,'profile',a.profile,'marketing',a.marketing,
   'consentVersion',a.consent_version,'createdAt',to_char(a.created_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"')) ORDER BY a.created_at)
  FROM journeys.applications a JOIN jsonb_array_elements(p_subject->'links') l ON l->>'issuer'=a.issuer AND l->>'subject'=a.subject),'[]'::jsonb));
END $$;

CREATE FUNCTION data.personal_data(p_subject jsonb) RETURNS jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
DECLARE person uuid:=(p_subject->>'personId')::uuid;BEGIN
 IF person IS NULL THEN RAISE EXCEPTION 'Person required' USING ERRCODE='22023'; END IF;
 RETURN jsonb_build_object(
  'notificationPreferences',coalesce((SELECT jsonb_agg(jsonb_build_object('purpose',purpose,'enabled',enabled,'updatedAt',data.utc_text(updated_at)) ORDER BY purpose)
    FROM data.notification_preferences WHERE person_id=person),'[]'::jsonb),
  'processingRestrictions',coalesce((SELECT jsonb_agg(jsonb_build_object('purpose',purpose,'appliedAt',data.utc_text(applied_at)) ORDER BY purpose)
    FROM data.processing_restrictions WHERE person_id=person),'[]'::jsonb));
END $$;

-- data's side of documents' data-request.restricted: the effects process_data_request used to write, applied once
-- per event by the consumer (EventStore::begin), and idempotent on their own as well.
CREATE FUNCTION data.apply_processing_restriction(p_request uuid,p_person uuid,p_purposes text[],p_actor jsonb,p_applied timestamptz) RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
DECLARE restricted_purpose text;BEGIN
 IF p_request IS NULL OR p_person IS NULL OR p_applied IS NULL OR coalesce(cardinality(p_purposes),0)=0
  OR NOT p_purposes<@ARRAY['MARKETING','ANALYTICS'] THEN RAISE EXCEPTION 'Invalid restriction fact' USING ERRCODE='22023'; END IF;
 IF EXISTS(SELECT 1 FROM data.processing_restrictions WHERE request_id=p_request) THEN RETURN false; END IF;
 FOREACH restricted_purpose IN ARRAY p_purposes LOOP
  INSERT INTO data.processing_restrictions VALUES(p_person,restricted_purpose,p_request,p_applied) ON CONFLICT DO NOTHING;
 END LOOP;
 IF 'MARKETING'=ANY(p_purposes) THEN
  INSERT INTO data.notification_preferences VALUES(p_person,'MARKETING',false,p_actor,p_applied) ON CONFLICT(person_id,purpose) DO UPDATE SET enabled=false,actor_context=EXCLUDED.actor_context,updated_at=EXCLUDED.updated_at;
  INSERT INTO data.notification_preference_history(person_id,purpose,enabled,actor_context) VALUES(p_person,'MARKETING',false,p_actor);
 END IF;
 RETURN true;
END $$;

-- ===================== documents =====================

-- What process_data_request needs composed before it runs: the subject of an EXPORT not yet decided, else null.
CREATE FUNCTION documents.data_request_subject(p_request uuid) RETURNS uuid
LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS
$$ SELECT r.person_id FROM documents.data_requests r WHERE r.id=p_request AND r.kind='EXPORT'
   AND NOT EXISTS(SELECT 1 FROM documents.data_request_outcomes o WHERE o.request_id=r.id) $$;

-- Own data only. p_parts merges the owners' personal_data parts (links, identityEvidenceCount, contacts,
-- applications, notificationPreferences, processingRestrictions); acceptances and statements are documents' own.
CREATE FUNCTION documents.personal_data_export(p_request uuid,p_person uuid,p_parts jsonb) RETURNS jsonb
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE part text;BEGIN
 IF jsonb_typeof(p_parts)<>'object' THEN RAISE EXCEPTION 'Personal data parts required' USING ERRCODE='22023'; END IF;
 FOREACH part IN ARRAY ARRAY['links','contacts','applications','notificationPreferences','processingRestrictions'] LOOP
  IF jsonb_typeof(p_parts->part)<>'array' THEN RAISE EXCEPTION 'Personal data part missing: %',part USING ERRCODE='22023'; END IF;
 END LOOP;
 IF jsonb_typeof(p_parts->'identityEvidenceCount')<>'number' THEN RAISE EXCEPTION 'Personal data part missing: identityEvidenceCount' USING ERRCODE='22023'; END IF;
 RETURN jsonb_build_object('formatVersion',1,'source','DOCUMENTS_PERSONAL_DATA_EXPORT_V1','label','SYNTHETIC_TST','requestId',p_request,'generatedAt',documents.utc_text(clock_timestamp()),
  'applications',p_parts->'applications',
  'contacts',p_parts->'contacts',
  'termsAcceptances',coalesce((SELECT jsonb_agg(jsonb_build_object('termsId',x.terms_id,'productVersionId',x.product_version_id,'channel',x.channel,'digest',x.digest,'acceptedAt',documents.utc_text(x.accepted_at)) ORDER BY x.accepted_at)
    FROM documents.acceptances x JOIN jsonb_array_elements(p_parts->'links') l ON l->>'issuer'=x.issuer AND l->>'subject'=x.subject),'[]'::jsonb),
  'notificationPreferences',p_parts->'notificationPreferences',
  'processingRestrictions',p_parts->'processingRestrictions',
  'statements',coalesce((SELECT jsonb_agg(jsonb_build_object('versionId',v.id,'accountId',v.account_id,'periodStart',v.period_start,'version',v.version,'contentDigest',v.content_digest) ORDER BY v.account_id,v.period_start,v.version)
    FROM documents.statement_versions v WHERE p_person=ANY(v.owners) AND NOT EXISTS(SELECT 1 FROM documents.statement_disposals d WHERE d.version_id=v.id)),'[]'::jsonb),
  'identityEvidence',jsonb_build_object('status','RESTRICTED_EVIDENCE','count',p_parts->'identityEvidenceCount',
    'note','Identity evidence is retained and released only through a supervised support review.'));
END $$;

CREATE FUNCTION documents.process_data_request(p_actor jsonb,p_person uuid,p_request uuid,p_granted text[],p_parts jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,documents AS $$
DECLARE r documents.data_requests;v documents.statement_versions;items jsonb:='[]';item jsonb;status text;allowed integer:=0;restricted integer:=0;outcome text;
 export jsonb;policy documents.retention_policies;stamp timestamptz:=clock_timestamp();restricted_purpose text;e jsonb;target uuid:=gen_random_uuid();
BEGIN
 PERFORM documents.require_records_actor(p_actor,p_person,ARRAY['records_officer'],p_granted);
 PERFORM pg_advisory_xact_lock(hashtextextended('documents.data-request:'||p_request,0));
 SELECT * INTO r FROM documents.data_requests WHERE id=p_request;
 IF NOT FOUND THEN RAISE EXCEPTION 'Data request unavailable' USING ERRCODE='P0002'; END IF;
 IF r.person_id=p_person THEN RAISE EXCEPTION 'Independent processing required'; END IF;
 IF EXISTS(SELECT 1 FROM documents.data_request_outcomes WHERE request_id=r.id) THEN RETURN documents.data_request_json(r,true); END IF;
 IF r.kind IN ('ACCESS','CORRECTION','DELETION') THEN
  FOR v IN SELECT * FROM documents.statement_versions s WHERE r.person_id=ANY(s.owners) OR documents.is_owner(s.account_id,r.person_id) ORDER BY s.account_id,s.period_start,s.version LOOP
   IF r.kind='ACCESS' THEN
    status:=CASE WHEN EXISTS(SELECT 1 FROM documents.statement_disposals WHERE version_id=v.id) THEN 'ALREADY_DISPOSED' ELSE 'INCLUDED' END;
    item:=jsonb_build_object('status',status);
   ELSIF r.kind='DELETION' THEN
    item:=documents.dispose_statement_internal(p_actor,p_person,v.id,'Verified customer deletion request',r.id);status:=item->>'status';
   ELSE
    status:='RESTRICTED_FINANCIAL_RECORD';
    item:=jsonb_build_object('status',status,'note','Statements reproduce immutable Core journal facts. Errors are corrected by linked journals and a superseding statement version.');
   END IF;
   IF status IN ('INCLUDED','DISPOSED','ALREADY_DISPOSED') THEN allowed:=allowed+1; ELSE restricted:=restricted+1; END IF;
   items:=items||(jsonb_build_object('recordClass','STATEMENT','versionId',v.id,'accountId',v.account_id,'periodStart',v.period_start,'version',v.version)||item);
  END LOOP;
  IF r.kind<>'ACCESS' THEN
   items:=items||jsonb_build_object('recordClass','CORE_JOURNAL','status','RESTRICTED_RETENTION','note','Native financial journals are immutable Core records outside document disposal.');
   restricted:=restricted+1;
  END IF;
 ELSIF r.kind='RESTRICTION' THEN
  FOREACH restricted_purpose IN ARRAY ARRAY['MARKETING','ANALYTICS'] LOOP
   items:=items||jsonb_build_object('recordClass',restricted_purpose||'_USE','status','APPLIED');allowed:=allowed+1;
  END LOOP;
  -- data applies the decision to its own tables from this event (data.apply_processing_restriction).
  e:=jsonb_build_object('eventId',target,'eventType','data-request.restricted','schemaVersion',1,'producer','documents','aggregateId',r.id,'aggregateVersion',1,
   'occurredAt',documents.utc_text(stamp),'correlationId',r.id,'causationId',r.id::text,'data',jsonb_build_object('requestId',r.id,'personId',r.person_id,
   'purposes',jsonb_build_array('MARKETING','ANALYTICS'),'actor',p_actor,'appliedAt',documents.utc_text(stamp)));
  INSERT INTO documents.outbox(event_id,aggregate_id,aggregate_version,document,fingerprint) VALUES(target,r.id,1,e,encode(sha256(convert_to(documents.canonical(e),'UTF8')),'hex'));
  items:=items||jsonb_build_object('recordClass','SERVICE_AND_SECURITY_NOTICES','status','RESTRICTED_LEGAL_BASIS','note','Security and service notices are required to operate the account.');
  items:=items||jsonb_build_object('recordClass','CORE_JOURNAL','status','RESTRICTED_RETENTION','note','Financial records continue to be processed to provide the account.');
  restricted:=restricted+2;
 ELSE
  IF jsonb_typeof(p_parts)<>'object' THEN RAISE EXCEPTION 'Personal data parts required' USING ERRCODE='22023'; END IF;
  items:=jsonb_build_array(jsonb_build_object('recordClass','PERSONAL_DATA','status','INCLUDED'),
   jsonb_build_object('recordClass','IDENTITY_EVIDENCE','status','RESTRICTED_EVIDENCE','note','Released only through a supervised support review.'));
  allowed:=1;restricted:=1;
 END IF;
 outcome:=CASE WHEN restricted=0 THEN 'ALLOWED' WHEN allowed=0 THEN 'RESTRICTED' ELSE 'PARTIALLY_RESTRICTED' END;
 INSERT INTO documents.data_request_outcomes VALUES(r.id,p_person,p_actor,outcome,items,documents.record_digest(jsonb_build_object('requestId',r.id,'outcome',outcome,'items',items)),stamp);
 IF r.kind IN ('ACCESS','EXPORT') THEN
  SELECT * INTO STRICT policy FROM documents.retention_policies WHERE record_class='DATA_EXPORT' AND effective_from<=documents.records_today() ORDER BY version DESC LIMIT 1;
  IF r.kind='ACCESS' THEN
   export:=jsonb_build_object('formatVersion',1,'source','DOCUMENTS_DATA_EXPORT_V1','label','SYNTHETIC_TST','requestId',r.id,'generatedAt',documents.utc_text(stamp),
    'statements',coalesce((SELECT jsonb_agg(x-'status' ORDER BY x->>'accountId',x->>'periodStart',(x->>'version')::int) FROM jsonb_array_elements(items) x WHERE x->>'status'='INCLUDED'),'[]'::jsonb),
    'retrieval','Each listed statement is retrieved separately through an authenticated single-use link.');
  ELSE
   export:=documents.personal_data_export(r.id,r.person_id,p_parts);
  END IF;
  INSERT INTO documents.data_exports VALUES(r.id,r.person_id,export,documents.record_digest(export),policy.id,documents.records_today()+policy.retain_days,stamp);
 END IF;
 PERFORM documents.audit(p_actor,p_person,'DATA_REQUEST_PROCESSED','COMPLETED',r.kind||'_'||outcome);
 RETURN documents.data_request_json(r,true);
END $$;

-- ===================== superseded signatures =====================

CREATE OR REPLACE FUNCTION documents.personal_data_export(p_request uuid,p_person uuid) RETURNS jsonb LANGUAGE plpgsql STABLE SET search_path=pg_catalog,documents AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the owners'' personal data parts (P5)' USING ERRCODE='0A000'; END $$;
CREATE OR REPLACE FUNCTION documents.process_data_request(p_actor jsonb,p_person uuid,p_request uuid,p_granted text[]) RETURNS jsonb LANGUAGE plpgsql VOLATILE SET search_path=pg_catalog,documents AS $$
BEGIN RAISE EXCEPTION 'Superseded: pass the owners'' personal data parts (P5)' USING ERRCODE='0A000'; END $$;
REVOKE ALL ON FUNCTION documents.personal_data_export(uuid,uuid),documents.process_data_request(jsonb,uuid,uuid,text[]) FROM PUBLIC,bank_documents;

REVOKE ALL ON FUNCTION controls.personal_data(jsonb),core.personal_data(jsonb),journeys.personal_data(jsonb),data.personal_data(jsonb),
 data.apply_processing_restriction(uuid,uuid,text[],jsonb,timestamptz),documents.data_request_subject(uuid),documents.personal_data_export(uuid,uuid,jsonb),
 documents.process_data_request(jsonb,uuid,uuid,text[],jsonb) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION controls.personal_data(jsonb) TO bank_controls;
GRANT EXECUTE ON FUNCTION core.personal_data(jsonb) TO bank_core;
GRANT EXECUTE ON FUNCTION journeys.personal_data(jsonb) TO bank_journeys;
GRANT EXECUTE ON FUNCTION data.personal_data(jsonb),data.apply_processing_restriction(uuid,uuid,text[],jsonb,timestamptz) TO bank_data;
GRANT EXECUTE ON FUNCTION documents.data_request_subject(uuid),documents.process_data_request(jsonb,uuid,uuid,text[],jsonb) TO bank_documents;
