import { msg, t } from "./i18n";

/* API codes the app shows as text (payment and application states, next steps, activity kinds). English keeps the
   historical lowercase rendering of the code; other languages use these labels. */
const words: Record<string, string> = {
  DRAFT: msg("draft"),
  ACCEPTED: msg("accepted"),
  CONTROLS_PENDING: msg("controls pending"),
  CONTROL_REVIEW: msg("control review"),
  EXPIRED: msg("expired"),
  DECLINED: msg("declined"),
  BLOCKED: msg("blocked"),
  SETTLED: msg("settled"),
  RESERVED: msg("reserved"),
  SUBMITTING: msg("submitting"),
  SUBMITTED: msg("submitted"),
  OUTCOME_UNKNOWN: msg("outcome unknown"),
  RAIL_PAUSED: msg("rail paused"),
  RECONCILING: msg("reconciling"),
  CANCELLED: msg("cancelled"),
  CANCELLATION_PENDING: msg("cancellation pending"),
  RETURNED: msg("returned"),
  MANUAL_REVIEW: msg("manual review"),
  INFORMATION_REQUIRED: msg("information required"),
  ACTIVE: msg("active"),
  COMPLETE_APPLICATION: msg("complete application"),
  AWAIT_CHECKS: msg("await checks"),
  AWAIT_CUSTOMER_INFORMATION: msg("await customer information"),
  REVIEW_INFORMATION: msg("review information"),
  VIEW_ACCOUNT: msg("view account"),
  SYNTHETIC_FUNDING: msg("synthetic funding"),
  INTERNAL_PAYMENT: msg("internal payment"),
  EXTERNAL_PAYMENT: msg("external payment"),
  EXTERNAL_RETURN: msg("external return"),
  INBOUND_CREDIT: msg("inbound credit"),
  CORRECTION: msg("correction"),
  PERIODIC_FEE: msg("periodic fee"),
  SAVINGS_INTEREST: msg("savings interest"),
  VAULT_DEPOSIT: msg("vault deposit"),
  VAULT_WITHDRAWAL: msg("vault withdrawal"),
  AUTO_SAVE: msg("auto save"),
  SPARE_CHANGE: msg("spare change"),
  ATM_WITHDRAWAL: msg("atm withdrawal"),
  BATCH_CREDIT: msg("batch credit"),
};
/** "CONTROLS_PENDING" -> "controls pending" / "controles pendentes"; unknown codes keep the English rendering. */
export function codeWords(code: string | undefined | null): string {
  if (!code) return "";
  const label = words[code];
  return label ? t(label) : code.replaceAll("_", " ").toLowerCase();
}
