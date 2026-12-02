import { useCallback, useEffect, useRef, useState } from "react";
import { PeriodicReview } from "./PeriodicReview";
import {
  Alert,
  Badge,
  message,
  useSession,
  value,
  type Schema,
  t,
  msg,
} from "@piggybank/web-core";
const availability: Record<
  Schema["PeriodicDisclosure"]["availability"],
  string
> = {
  CURRENT_PREVIEW: msg("Current preview"),
  UPCOMING_PREVIEW: msg("Upcoming preview"),
  ENDED_PREVIEW: msg("Earlier preview"),
};
export function PeriodicDisclosures({
  accountId,
  selected,
}: {
  accountId: string;
  selected?: string;
}) {
  const { client } = useSession();
  const [page, setPage] = useState<Schema["PeriodicDisclosurePage"]>(),
    [detail, setDetail] = useState<Schema["PeriodicDisclosure"]>();
  const [error, setError] = useState("");
  const generation = useRef(0),
    scope = useRef(accountId + ":" + (selected ?? ""));
  const currentScope = accountId + ":" + (selected ?? "");
  scope.current = currentScope;
  const load = useCallback(async () => {
    const request = ++generation.current;
    try {
      const [list, item] = await Promise.all([
        client
          .GET("/api/v1/accounts/{id}/periodic-disclosures", {
            params: { path: { id: accountId } },
          })
          .then((result) =>
            result.response.status === 422 ? undefined : value(result),
          ),
        selected
          ? client
              .GET("/api/v1/accounts/{id}/periodic-disclosures/{policyId}", {
                params: { path: { id: accountId, policyId: selected } },
              })
              .then(value)
          : Promise.resolve(undefined),
      ]);
      if (request !== generation.current || scope.current !== currentScope)
        return;
      if (
        (list && list.accountId !== accountId) ||
        (item &&
          (item.material.accountId !== accountId ||
            item.material.policy.id !== selected))
      )
        throw new Error(
          t("Disclosure account or rule does not match this page."),
        );
      setPage(list);
      setDetail(item);
      setError(
        list
          ? ""
          : t(
              "The complete rule list exceeds the supported limit. A saved rule link can still be read.",
            ),
      );
    } catch (e) {
      if (request === generation.current && scope.current === currentScope) {
        setPage(undefined);
        setDetail(undefined);
        setError(message(e));
      }
    }
  }, [client, accountId, selected, currentScope]);
  useEffect(() => {
    setPage(undefined);
    setDetail(undefined);
    void load();
    return () => {
      generation.current++;
    };
  }, [load]);
  return (
    <section
      className="card periodic-disclosures"
      aria-label={t("Periodic rule previews")}
    >
      <div className="spread">
        <div>
          <span className="eyebrow">{t("Understand the rule")}</span>
          <h2>{t("Periodic rule previews")}</h2>
        </div>
        <button className="quiet" onClick={() => void load()}>
          {t("Refresh rule previews")}
        </button>
      </div>
      <p>
        {t(
          "Reading these calculation previews does not enroll you or authorize a fee or interest credit. Financial enrollment requires separate terms, your explicit acceptance and activation.",
        )}
      </p>
      {error && <Alert>{error}</Alert>}
      {page && !page.items.length && (
        <p className="muted">
          {t(
            "No current or upcoming periodic rule previews have been published for this account product.",
          )}
        </p>
      )}
      {page && (
        <div className="disclosure-register">
          {page.items.map((item) => (
            <a
              className="disclosure-link"
              key={item.material.policy.id}
              href={
                "#/accounts/" +
                accountId +
                "/periodic/" +
                item.material.policy.id
              }
              aria-current={
                selected === item.material.policy.id ? "page" : undefined
              }
            >
              <strong>{item.material.title}</strong>
              <Badge>{t(availability[item.availability])}</Badge>
              <span>
                {t("{code} · Version {version}", {
                  code: item.material.policy.code,
                  version: item.material.policy.version,
                })}
              </span>
              <small>
                {t("{from} to {until} exclusive", {
                  from: item.material.policy.effectiveFrom,
                  until: item.material.policy.effectiveUntil,
                })}
              </small>
            </a>
          ))}
        </div>
      )}
      {detail &&
        detail.material.accountId === accountId &&
        detail.material.policy.id === selected && (
          <article aria-label={t("Selected periodic disclosure")}>
            <h3>{detail.material.title}</h3>
            <Badge>{t(availability[detail.availability])}</Badge>
            <div
              className="disclosure-text"
              data-testid="periodic-disclosure-text"
            >
              {detail.material.text}
            </div>
            <details>
              <summary>{t("Version and verification")}</summary>
              <dl className="details">
                <dt>{t("Disclosure version")}</dt>
                <dd>{detail.material.formatVersion}</dd>
                <dt>{t("Rule reference")}</dt>
                <dd>{detail.material.policy.id}</dd>
                <dt>{t("Account reference")}</dt>
                <dd>{detail.material.accountId}</dd>
                <dt>{t("Approved policy digest")}</dt>
                <dd>{detail.material.policyDigest}</dd>
                <dt>{t("Disclosure digest")}</dt>
                <dd data-testid="periodic-disclosure-digest">
                  {detail.digest}
                </dd>
                <dt>{t("Observed at (UTC)")}</dt>
                <dd>{detail.observedAt}</dd>
              </dl>
            </details>
          </article>
        )}
      {selected && (
        <PeriodicReview
          key={accountId + ":" + selected}
          accountId={accountId}
          policyId={selected}
          disclosure={
            detail &&
            detail.material.accountId === accountId &&
            detail.material.policy.id === selected
              ? detail
              : undefined
          }
        />
      )}
    </section>
  );
}
