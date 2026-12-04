-- P5 step 5F (ADR 0003): data's quality cases live in controls, reached by events, not by writing controls' tables.
--
-- data.quality_scan opened a controls case directly (controls.open_case), acknowledging an alert closed the case in
-- controls' tables, and the quality view joined controls.cases for the case state. Instead:
--  * data chooses the case id when it opens an alert and announces data-quality.detected (alert, case, resource,
--    next action, severity). controls opens the case from it, once (queue controls-data-quality-v1);
--  * acknowledging announces data-quality.acknowledged (alert, case, actor, person). controls closes the case and
--    records the action, once. Both events come from data's outbox in order on one queue, so the close finds the case;
--    if it ever does not, the close fails and is retried in place;
--  * data keeps each of its cases' state from controls' case.changed (queue data-cases-v1). Only a newer case version
--    replaces the state, so redelivery and reordering are harmless. The migration copied the current state of the
--    existing alerts' cases.
-- data also gets its own canonical JSON for event fingerprints, instead of core's.

-- ===================== data's events =====================

CREATE FUNCTION data.canonical(p_value jsonb) RETURNS text
LANGUAGE plpgsql IMMUTABLE STRICT SET search_path=pg_catalog,data AS $$
DECLARE result text;
BEGIN
 CASE jsonb_typeof(p_value)
 WHEN 'object' THEN SELECT '{'||coalesce(string_agg(to_jsonb(k)::text||':'||data.canonical(v),',' ORDER BY k COLLATE "C"),'')||'}' INTO result FROM jsonb_each(p_value) AS t(k,v);
 WHEN 'array' THEN SELECT '['||coalesce(string_agg(data.canonical(v),',' ORDER BY n),'')||']' INTO result FROM jsonb_array_elements(p_value) WITH ORDINALITY AS t(v,n);
 ELSE result:=p_value::text;
 END CASE;
 RETURN result;
END $$;

-- One data event as the only version of its aggregate.
CREATE FUNCTION data.stage_event(p_type text,p_aggregate uuid,p_data jsonb) RETURNS uuid
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
DECLARE target uuid:=gen_random_uuid();e jsonb;BEGIN
 e:=jsonb_build_object('eventId',target,'eventType',p_type,'schemaVersion',1,'producer','data','aggregateId',p_aggregate,'aggregateVersion',1,
  'occurredAt',data.utc_text(clock_timestamp()),'correlationId',p_aggregate,'causationId',p_aggregate::text,'data',p_data);
 INSERT INTO data.outbox(event_id,aggregate_id,aggregate_version,document,fingerprint) VALUES(target,p_aggregate,1,e,encode(sha256(convert_to(data.canonical(e),'UTF8')),'hex'));
 RETURN target;
END $$;

-- ===================== data's case states =====================

CREATE TABLE data.quality_case_states(case_id uuid PRIMARY KEY,state text NOT NULL CHECK(state IN ('OPEN','INFORMATION_REQUIRED','PROPOSED','CLOSED')),
 version bigint NOT NULL CHECK(version>0),recorded_at timestamptz NOT NULL DEFAULT clock_timestamp());
CREATE INDEX quality_alert_case ON data.quality_alerts(case_id);

-- From controls' case.changed: kept only for data's own alerts' cases, and only when newer.
CREATE FUNCTION data.record_case_state(p_case uuid,p_state text,p_version bigint) RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$ BEGIN
 IF p_case IS NULL OR p_state IS NULL OR coalesce(p_version,0)<1 THEN RAISE EXCEPTION 'Invalid case fact' USING ERRCODE='22023'; END IF;
 IF NOT EXISTS(SELECT 1 FROM data.quality_alerts WHERE case_id=p_case) THEN RETURN false; END IF;
 INSERT INTO data.quality_case_states(case_id,state,version) VALUES(p_case,p_state,p_version)
  ON CONFLICT(case_id) DO UPDATE SET state=EXCLUDED.state,version=EXCLUDED.version,recorded_at=clock_timestamp() WHERE data.quality_case_states.version<EXCLUDED.version;
 RETURN FOUND;
END $$;

-- ===================== controls' side =====================

CREATE FUNCTION controls.open_data_case(p_case uuid,p_alert uuid,p_resource uuid,p_next text,p_severity text) RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$
DECLARE made uuid;BEGIN
 IF p_case IS NULL OR p_alert IS NULL OR p_resource IS NULL OR coalesce(length(p_next),0)=0 OR p_severity IS NULL OR p_severity NOT IN ('MEDIUM','HIGH')
 THEN RAISE EXCEPTION 'Invalid data quality case' USING ERRCODE='22023'; END IF;
 INSERT INTO controls.cases(id,kind,origin_id,resource_id,queue,severity,next_action,deadline) VALUES(p_case,'DATA',p_alert,p_resource,'data-operations',p_severity,p_next,clock_timestamp()+interval '4 hours')
  ON CONFLICT DO NOTHING RETURNING id INTO made;
 IF made IS NULL THEN RETURN false; END IF;
 PERFORM controls.case_changed(made,jsonb_build_object('issuer','urn:piggybank:worker','subject','data-quality'),'case.created');
 RETURN true;
END $$;

CREATE FUNCTION controls.close_data_case(p_case uuid,p_actor jsonb,p_person uuid) RETURNS boolean
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,controls AS $$ BEGIN
 IF p_case IS NULL OR p_person IS NULL OR jsonb_typeof(p_actor)<>'object' OR coalesce(length(p_actor->>'issuer'),0)=0 OR coalesce(length(p_actor->>'subject'),0)=0
 THEN RAISE EXCEPTION 'Invalid data quality acknowledgement' USING ERRCODE='22023'; END IF;
 PERFORM 1 FROM controls.cases WHERE id=p_case AND kind='DATA';
 IF NOT FOUND THEN RAISE EXCEPTION 'Data quality case not opened yet' USING ERRCODE='P0002'; END IF;
 UPDATE controls.cases SET state='CLOSED',next_action='COMPLETE',owner_person=coalesce(owner_person,p_person),version=version+1,updated_at=clock_timestamp() WHERE id=p_case AND state<>'CLOSED';
 IF NOT FOUND THEN RETURN false; END IF;
 INSERT INTO controls.case_actions VALUES(gen_random_uuid(),p_case,p_actor->>'issuer',p_actor->>'subject','data-quality.acknowledged','CONDITION_CLEARED',clock_timestamp());
 PERFORM controls.case_changed(p_case,p_actor,'case.closed');
 RETURN true;
END $$;

-- ===================== data's quality functions =====================

-- A new alert's case is opened by controls from data-quality.detected.
CREATE OR REPLACE FUNCTION data.quality_scan(p_facts jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
DECLARE f record;a data.quality_alerts;opened integer:=0;cleared integer:=0;target uuid;made uuid;severity text;seen text[]:='{}';BEGIN
 PERFORM pg_advisory_xact_lock(hashtextextended('data.quality-scan',0));
 FOR f IN SELECT * FROM data.quality_findings(p_facts) LOOP
  seen:=seen||(f.check_code||'|'||f.subject);
  SELECT * INTO a FROM data.quality_alerts WHERE check_code=f.check_code AND subject=f.subject AND state='OPEN';
  IF FOUND THEN
   UPDATE data.quality_alerts SET last_detected_at=clock_timestamp(),observation=f.observation WHERE id=a.id AND observation IS DISTINCT FROM f.observation;
  ELSE
   target:=gen_random_uuid();
   made:=gen_random_uuid();
   severity:=CASE WHEN f.check_code IN ('MISSING_FINANCIAL_EVENT','STALE_PROJECTION','UNDELIVERED_EVENTS') THEN 'HIGH' ELSE 'MEDIUM' END;
   INSERT INTO data.quality_alerts VALUES(target,f.check_code,f.subject,'OPEN',data.quality_next_action(f.check_code),f.observation,made,clock_timestamp(),clock_timestamp(),NULL,NULL,NULL,NULL);
   INSERT INTO data.quality_alert_history VALUES(target,1,'OPEN',f.observation,clock_timestamp());
   PERFORM data.stage_event('data-quality.detected',target,jsonb_build_object('alertId',target,'caseId',made,'checkCode',f.check_code,
    'resourceId',coalesce((f.observation->>'batchId')::uuid,(f.observation->>'accountId')::uuid,(f.observation->>'paymentId')::uuid,(f.observation->>'notificationId')::uuid,target),
    'nextAction',data.quality_next_action(f.check_code),'severity',severity));
   opened:=opened+1;
  END IF;
 END LOOP;
 FOR a IN SELECT * FROM data.quality_alerts WHERE state='OPEN' AND NOT ((check_code||'|'||subject)=ANY(seen)) LOOP
  UPDATE data.quality_alerts SET state='CLEARED',cleared_at=clock_timestamp() WHERE id=a.id;
  INSERT INTO data.quality_alert_history VALUES(a.id,(SELECT max(version)+1 FROM data.quality_alert_history WHERE alert_id=a.id),'CLEARED',a.observation,clock_timestamp());
  cleared:=cleared+1;
 END LOOP;
 RETURN jsonb_build_object('opened',opened,'cleared',cleared,'open',(SELECT count(*) FROM data.quality_alerts WHERE state='OPEN'));
END $$;

-- Closing the case is controls' reaction to data-quality.acknowledged.
CREATE OR REPLACE FUNCTION data.acknowledge_quality_alert(p_actor jsonb,p_person uuid,p_alert uuid,p_note text) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
DECLARE a data.quality_alerts;BEGIN
 PERFORM data.require_staff(p_actor,p_person,ARRAY['data_steward']);
 SELECT * INTO a FROM data.quality_alerts WHERE id=p_alert FOR UPDATE;IF NOT FOUND THEN RAISE EXCEPTION 'Alert unavailable' USING ERRCODE='P0002'; END IF;
 IF a.acknowledged_at IS NOT NULL THEN RETURN jsonb_build_object('id',a.id,'acknowledged',false); END IF;
 IF length(trim(coalesce(p_note,''))) NOT BETWEEN 3 AND 500 THEN RAISE EXCEPTION 'Acknowledgement note required' USING ERRCODE='22023'; END IF;
 IF a.check_code='NOTIFICATION_FAILED' THEN
  -- The acknowledged failure is no longer a finding: clear this alert as the next scan would (P5 step 5E).
  UPDATE data.notifications SET failure_acknowledged=true WHERE id=a.subject::uuid;
  IF a.state='OPEN' THEN
   UPDATE data.quality_alerts SET state='CLEARED',cleared_at=clock_timestamp() WHERE id=a.id;
   INSERT INTO data.quality_alert_history VALUES(a.id,(SELECT max(version)+1 FROM data.quality_alert_history WHERE alert_id=a.id),'CLEARED',a.observation,clock_timestamp());
  END IF;
  SELECT * INTO a FROM data.quality_alerts WHERE id=p_alert;
 END IF;
 IF a.state='OPEN' THEN RAISE EXCEPTION 'Condition persists; repair the source first'; END IF;
 UPDATE data.quality_alerts SET acknowledged_by=p_person,acknowledged_at=clock_timestamp(),acknowledgement=trim(p_note) WHERE id=a.id;
 PERFORM data.stage_event('data-quality.acknowledged',md5('data-quality.acknowledged:'||a.id)::uuid,
  jsonb_build_object('alertId',a.id,'caseId',a.case_id,'actor',p_actor,'personId',p_person));
 RETURN jsonb_build_object('id',a.id,'acknowledged',true);
END $$;

-- The case state is data's own copy; PENDING until controls has opened the case.
CREATE OR REPLACE FUNCTION data.quality_view(p_actor jsonb,p_person uuid,p_facts jsonb) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$
DECLARE newest_journal timestamptz;newest_projection timestamptz;oldest timestamptz;BEGIN
 PERFORM data.require_staff(p_actor,p_person,ARRAY['data_steward','case_reviewer','case_approver','operations_replay']);
 IF jsonb_typeof(p_facts->'ledger'->'batches')<>'array' THEN RAISE EXCEPTION 'Ledger quality facts required' USING ERRCODE='22023'; END IF;
 newest_journal:=(p_facts->'ledger'->>'newestJournalAt')::timestamptz;
 SELECT max(recorded_at) INTO newest_projection FROM data.transaction_views;
 SELECT min((b->>'postedAt')::timestamptz) INTO oldest FROM jsonb_array_elements(p_facts->'ledger'->'batches') b
  WHERE (b->>'postedAt')::timestamptz>clock_timestamp()-interval '7 days' AND NOT EXISTS(SELECT 1 FROM data.transaction_views t WHERE t.batch_id=(b->>'batchId')::uuid);
 RETURN jsonb_build_object('asOf',data.utc_text(clock_timestamp()),
  'freshness',jsonb_build_object('projection','data.transaction_views','newestJournalAt',data.utc_text(newest_journal),'newestProjectedAt',data.utc_text(newest_projection),
   'oldestUnprojectedAt',data.utc_text(oldest),'lagSeconds',CASE WHEN oldest IS NULL THEN 0 ELSE floor(extract(epoch FROM clock_timestamp()-oldest))::bigint END,'objectiveSeconds',(SELECT seconds FROM data.quality_thresholds WHERE check_code='STALE_PROJECTION'),
   'status',CASE WHEN oldest IS NULL THEN 'CURRENT' WHEN oldest>clock_timestamp()-data.threshold('STALE_PROJECTION') THEN 'WITHIN_OBJECTIVE' ELSE 'STALE' END),
  'alerts',coalesce((SELECT jsonb_agg(jsonb_build_object('id',q.id,'checkCode',q.check_code,'subject',q.subject,'state',q.state,'nextAction',q.next_action,'observation',q.observation,'caseId',q.case_id,
    'caseState',coalesce(c.state,'PENDING'),'firstDetectedAt',data.utc_text(q.first_detected_at),'lastDetectedAt',data.utc_text(q.last_detected_at),'clearedAt',data.utc_text(q.cleared_at),'acknowledgedAt',data.utc_text(q.acknowledged_at),'acknowledgement',q.acknowledgement)
    ORDER BY (q.state='OPEN') DESC,q.first_detected_at DESC) FROM (SELECT * FROM data.quality_alerts ORDER BY (state='OPEN') DESC,first_detected_at DESC LIMIT 100) q LEFT JOIN data.quality_case_states c ON c.case_id=q.case_id),'[]'::jsonb),
  'repairs',coalesce((SELECT jsonb_agg(jsonb_build_object('id',id,'batchId',batch_id,'rowsInserted',rows_inserted,'recordedAt',data.utc_text(recorded_at)) ORDER BY recorded_at DESC) FROM (SELECT * FROM data.projection_repairs ORDER BY recorded_at DESC LIMIT 20) r),'[]'::jsonb));
END $$;

REVOKE ALL ON FUNCTION data.canonical(jsonb),data.stage_event(text,uuid,jsonb),data.record_case_state(uuid,text,bigint),
 controls.open_data_case(uuid,uuid,uuid,text,text),controls.close_data_case(uuid,jsonb,uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION data.record_case_state(uuid,text,bigint) TO bank_data;
GRANT EXECUTE ON FUNCTION controls.open_data_case(uuid,uuid,uuid,text,text),controls.close_data_case(uuid,jsonb,uuid) TO bank_controls;

-- ===================== existing cases =====================

INSERT INTO data.quality_case_states(case_id,state,version)
 SELECT c.id,c.state,c.version FROM controls.cases c WHERE c.id IN (SELECT case_id FROM data.quality_alerts) ON CONFLICT DO NOTHING;
