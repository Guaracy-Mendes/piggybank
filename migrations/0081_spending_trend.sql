-- owner: core (consumer workspace). Official UI increment (schema 81): UI-18 cross-period spending drilldown.
-- Expand-only: core.consumer_analytics keeps its full 0076 body and output, and adds 'trend', the six UTC months
-- ending with the current one (oldest first, months without movements included as zero). Each month carries native
-- income and spending, its categories by amount and each category's top five merchants. The same movement rules
-- apply as for the current month: owned accounts only, vault/brokerage/automatic-saving transfers excluded.
CREATE OR REPLACE FUNCTION core.consumer_analytics(p_person uuid) RETURNS jsonb LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,core AS $$
DECLARE start_day date:=(date_trunc('month',clock_timestamp() AT TIME ZONE 'UTC'))::date;BEGIN
 RETURN (WITH movements AS(
 SELECT j.id,j.business_date,j.posting_kind,sum(e.delta::numeric) delta,max(coalesce(m.category,'Other')) category,max(coalesce(m.note,'')) merchant
 FROM core.journal_entries e JOIN core.journal_batches j ON j.id=e.batch_id JOIN core.account_relationships r ON r.account_id=e.account_id AND r.person_id=p_person AND r.kind='OWNER' AND r.revoked_at IS NULL LEFT JOIN core.consumer_metadata m ON m.batch_id=e.batch_id AND m.account_id=e.account_id
 WHERE j.business_date>=start_day-interval '3 months' AND j.business_date<start_day+interval '1 month' AND j.posting_kind NOT IN('VAULT_DEPOSIT','VAULT_WITHDRAWAL','AUTO_SAVE','SPARE_CHANGE','MERCHANT_SAVE','SHARED_WITHDRAWAL','BROKER_DEPOSIT','BROKER_WITHDRAWAL') GROUP BY j.id
 ),cats AS(SELECT category,coalesce(sum(-delta) FILTER(WHERE delta<0 AND business_date>=start_day),0) spent,coalesce(sum(-delta) FILTER(WHERE delta<0 AND business_date>=start_day-interval '1 month' AND business_date<start_day),0) previous,coalesce(sum(-delta) FILTER(WHERE delta<0 AND business_date<start_day),0)/3 average FROM movements GROUP BY category)
 SELECT jsonb_build_object('from',start_day,'to',(start_day+interval '1 month')::date,'incomeMinor',coalesce((SELECT sum(delta) FROM movements WHERE delta>0 AND business_date>=start_day),0)::text,'spentMinor',coalesce((SELECT sum(-delta) FROM movements WHERE delta<0 AND business_date>=start_day),0)::text,
 'categories',coalesce((SELECT jsonb_agg(jsonb_build_object('category',c.category,'spentMinor',trunc(c.spent)::text,'averageMinor',trunc(c.average)::text,'budgetMinor',(b.limit_minor+CASE WHEN b.rollover THEN greatest(0,b.limit_minor-c.previous) ELSE 0 END)::text)) FROM cats c LEFT JOIN core.consumer_budgets b ON b.person_id=p_person AND b.category=c.category),'[]'::jsonb),
 'merchants',coalesce((SELECT jsonb_agg(x) FROM(SELECT jsonb_build_object('name',coalesce(nullif(merchant,''),'Unspecified merchant'),'spentMinor',sum(-delta)::text,'visits',count(*)) x FROM movements WHERE delta<0 AND business_date>=start_day GROUP BY merchant ORDER BY sum(-delta) DESC LIMIT 10) m),'[]'::jsonb),
 'trend',core.consumer_spending_trend(p_person,start_day)));
END $$;

CREATE FUNCTION core.consumer_spending_trend(p_person uuid,p_current date) RETURNS jsonb LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog,core AS $$
 WITH months AS(SELECT generate_series(p_current-interval '5 months',p_current,interval '1 month')::date AS month),
 movements AS(
  SELECT j.id,date_trunc('month',j.business_date)::date AS month,sum(e.delta::numeric) delta,max(coalesce(m.category,'Other')) category,coalesce(nullif(max(coalesce(m.note,'')),''),'Unspecified merchant') merchant
  FROM core.journal_entries e JOIN core.journal_batches j ON j.id=e.batch_id JOIN core.account_relationships r ON r.account_id=e.account_id AND r.person_id=p_person AND r.kind='OWNER' AND r.revoked_at IS NULL LEFT JOIN core.consumer_metadata m ON m.batch_id=e.batch_id AND m.account_id=e.account_id
  WHERE j.business_date>=p_current-interval '5 months' AND j.business_date<p_current+interval '1 month' AND j.posting_kind NOT IN('VAULT_DEPOSIT','VAULT_WITHDRAWAL','AUTO_SAVE','SPARE_CHANGE','MERCHANT_SAVE','SHARED_WITHDRAWAL','BROKER_DEPOSIT','BROKER_WITHDRAWAL') GROUP BY j.id,2
 ),
 categories AS(SELECT month,category,sum(-delta) spent FROM movements WHERE delta<0 GROUP BY month,category),
 merchants AS(SELECT month,category,merchant,sum(-delta) spent,count(*) visits,row_number() OVER(PARTITION BY month,category ORDER BY sum(-delta) DESC,merchant) rank
  FROM movements WHERE delta<0 GROUP BY month,category,merchant)
 SELECT jsonb_agg(jsonb_build_object(
  'month',x.month,
  'incomeMinor',coalesce((SELECT sum(delta) FROM movements v WHERE v.month=x.month AND delta>0),0)::text,
  'spentMinor',coalesce((SELECT sum(-delta) FROM movements v WHERE v.month=x.month AND delta<0),0)::text,
  'categories',coalesce((SELECT jsonb_agg(jsonb_build_object('category',c.category,'spentMinor',c.spent::text,
     'merchants',(SELECT jsonb_agg(jsonb_build_object('name',t.merchant,'spentMinor',t.spent::text,'visits',t.visits) ORDER BY t.rank) FROM merchants t WHERE t.month=c.month AND t.category=c.category AND t.rank<=5))
     ORDER BY c.spent DESC,c.category) FROM categories c WHERE c.month=x.month),'[]'::jsonb)
 ) ORDER BY x.month) FROM months x
$$;
REVOKE ALL ON FUNCTION core.consumer_spending_trend(uuid,date) FROM PUBLIC;
