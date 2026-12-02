import { Badge, msg, t } from "@piggybank/web-core";
const labels: Record<string, string> = {
  DRAFT: msg("In progress"),
  SUBMITTING: msg("Submitted"),
  CONTROLS_PENDING: msg("Checks in progress"),
  MANUAL_REVIEW: msg("With our team"),
  INFORMATION_REQUIRED: msg("Information needed"),
  DECLINED: msg("Application declined"),
  ACTIVE: msg("Account ready"),
  EXPIRED: msg("Expired"),
  OPEN: msg("Open"),
  PROPOSED: msg("Under review"),
  CLOSED: msg("Closed"),
};

export function StateBadge({ state }: { state: string }) {
  return (
    <Badge
      tone={
        state === "ACTIVE" || state === "CLOSED"
          ? "good"
          : state === "DECLINED"
            ? "danger"
            : state === "DRAFT"
              ? "neutral"
              : "attention"
      }
    >
      {labels[state]
        ? t(labels[state])
        : state.toLowerCase().replaceAll("_", " ")}
    </Badge>
  );
}

export function PageTitle({
  eyebrow,
  title,
  description,
}: {
  eyebrow: string;
  title: string;
  description: string;
}) {
  return (
    <div className="page-heading">
      <span className="eyebrow">{eyebrow}</span>
      <h1>{title}</h1>
      <p className="muted">{description}</p>
    </div>
  );
}
