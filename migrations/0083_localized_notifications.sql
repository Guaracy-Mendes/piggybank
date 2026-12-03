-- owner: data (customer notices). Microservices P6c (ADR 0003): customers read notices in their language.
-- Expand-only: data.customer_messages keeps its full 0063 body and output, and adds each notice's 'template' code and
-- 'params', so the API can render the subject and body in the reader's language (pt-BR, en, es-MX) from the same
-- facts. data.render_notification still supplies the English text; simulated deliveries are unchanged.
CREATE OR REPLACE FUNCTION data.customer_messages(p_actor jsonb,p_person uuid) RETURNS jsonb
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,data AS $$ BEGIN
 PERFORM documents.require_periodic_actor(p_actor,p_person,false);
 RETURN jsonb_build_object(
  'purposes',(SELECT jsonb_agg(jsonb_build_object('code',p.code,'mandatory',p.mandatory,'description',p.description,'enabled',data.purpose_enabled(p_person,p.code)) ORDER BY p.code) FROM data.notification_purposes p),
  'messages',coalesce((SELECT jsonb_agg(jsonb_build_object('id',n.id,'purpose',n.purpose,'channel',n.channel,'recipient',n.recipient,'state',n.state,'createdAt',data.utc_text(n.created_at),
    'deliveredAt',data.utc_text(n.delivered_at),'subject',r.subject,'body',r.body,'template',n.template,'params',n.params) ORDER BY n.created_at DESC)
    FROM (SELECT * FROM data.notifications WHERE person_id=p_person AND state IN ('PENDING','DELIVERED','FAILED') ORDER BY created_at DESC LIMIT 50) n CROSS JOIN LATERAL data.render_notification(n.template,n.params) r),'[]'::jsonb));
END $$;
