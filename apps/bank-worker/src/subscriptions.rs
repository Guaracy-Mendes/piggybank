//! The worker's consumer queues, shared with `bank-fixture-cleanup` so that removing a test namespace removes every
//! queue the worker declared in it.
use bank_platform::{broker::Subscription, database::Module};

/// Queues the worker's consumers own. They are declared before the relay publishes (see `broker::Broker::declare`).
pub fn subscriptions() -> Vec<Subscription> {
    vec![
        Subscription {
            consumer: "data-operation-v1",
            bindings: vec![(Module::Platform, "operation.changed")],
        },
        Subscription {
            consumer: bank_data::CONSUMER,
            bindings: vec![(Module::Core, "#")],
        },
        Subscription {
            consumer: bank_data::alerts::SECURITY_CONSUMER,
            bindings: vec![
                (Module::Controls, "recovery.completed"),
                (Module::Documents, "data-request.restricted"),
            ],
        },
        Subscription {
            consumer: bank_controls::monitoring::MONITORING_CONSUMER,
            bindings: vec![(Module::Core, "journal.batch-posted")],
        },
        Subscription {
            consumer: bank_documents::statements::ACCOUNTS_CONSUMER,
            bindings: vec![(Module::Core, "account.changed")],
        },
        Subscription {
            consumer: bank_data::alerts::IDENTITY_CONSUMER,
            bindings: vec![(Module::Controls, "person.linked")],
        },
        Subscription {
            consumer: bank_data::alerts::NOTICES_CONSUMER,
            bindings: vec![
                (Module::Documents, "statement.published"),
                (Module::Documents, "data-request.completed"),
            ],
        },
        Subscription {
            consumer: bank_controls::monitoring::DATA_QUALITY_CONSUMER,
            bindings: vec![
                (Module::Data, "data-quality.detected"),
                (Module::Data, "data-quality.acknowledged"),
            ],
        },
        Subscription {
            consumer: bank_data::alerts::CASES_CONSUMER,
            bindings: vec![(Module::Controls, "case.changed")],
        },
        Subscription {
            consumer: bank_controls::audit::AUDIT_CONSUMER,
            bindings: vec![
                (Module::Data, "audit.recorded"),
                (Module::Finance, "audit.recorded"),
                (Module::Payments, "audit.recorded"),
            ],
        },
        Subscription {
            consumer: bank_controls::monitoring::FINANCE_CASES_CONSUMER,
            bindings: vec![(Module::Finance, "liquidity-case.requested")],
        },
        Subscription {
            consumer: bank_finance::forecasting::CASES_CONSUMER,
            bindings: vec![(Module::Controls, "case.changed")],
        },
    ]
}
