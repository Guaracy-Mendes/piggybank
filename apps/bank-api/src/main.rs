use bank_controls::entitlements::Entitlements;
use bank_platform::{
    config::Config, database::Module, health, init_tracing, service::Service, shutdown_signal,
};
mod accounts;
mod administration;
mod analytics;
mod approvals;
mod assisted;
mod atm;
mod audiences;
mod batch;
mod cases;
mod consumer;
mod consumer_pdf;
mod delegations;
mod documents;
mod finance;
mod ingress;
mod internal;
mod journeys;
mod liquidity;
mod metrics;
mod monitoring;
mod notices;
mod notifications;
mod operations;
mod partners;
mod payments;
mod periodic_offers;
mod providers;
mod remote;
mod routing;
mod security;
mod servicing;
mod terms;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_tracing();
    let service = Service::from_env()?;
    let config = Config::load(service.api_port())?;
    validate_secret_files()?;
    let listener = tokio::net::TcpListener::bind(config.bind).await?;
    tracing::info!(address = %config.bind, service = service.deployable(), "starting synthetic local runtime");
    let identity = bank_identity::IdentityService::new().await?;
    // Controls reads its own catalogue in process; every other service asks controls' internal API
    // (`bank_controls::authority::Authority`, in process only in the co-located deployment). Pools are shared per
    // role, so this connects at most once.
    let controls = async || anyhow::Ok(Entitlements::new(Module::Controls.connect().await?));
    let gateway = ingress::Ingress::new().await?;
    // P5 (ADR 0003): BANK_SERVICE selects one domain service's routes (default `all`, the co-located deployment).
    // Dependencies are built only for the routes this process serves, and a decoupled service holds only its own
    // modules' roles: what it needs from another owner comes through that owner's internal API (`remote.rs`).
    // Every service also serves health, metrics and the public contract.
    let journeys = tokio::sync::OnceCell::new();
    let journeys = || async {
        journeys
            .get_or_try_init(bank_journeys::local)
            .await
            .cloned()
    };
    let payments = tokio::sync::OnceCell::new();
    let payments = || async {
        payments
            .get_or_try_init(bank_payments::local)
            .await
            .cloned()
    };
    let core = async || anyhow::Ok(bank_core::Core::new(Module::Core.connect().await?));
    let mut app = health::router(config, service.deployable()).merge(metrics::router(service));
    // Every service serves its operations facts and trace parts: controls composes the report and traces, data checks outboxes.
    for owner in Service::DOMAIN {
        if service.runs(owner) {
            app = app
                .merge(internal::operations(identity.clone(), owner))
                .merge(internal::personal_data(identity.clone(), owner))
                .merge(internal::kpi_facts(identity.clone(), owner));
        }
    }
    if service.runs(Service::Controls) {
        let controls = controls().await?;
        let checks = bank_controls::checks::Checks::new(Module::Controls.connect().await?)?;
        let ledger = remote::Ledger::new(service).await?;
        app = app
            .merge(bank_identity::router(identity.clone()))
            .merge(monitoring::router(
                identity.clone(),
                bank_controls::monitoring::Monitoring::new(Module::Controls.connect().await?),
                controls.clone(),
                remote::Operations::new(service)?,
            ))
            .merge(security::router(
                identity.clone(),
                bank_controls::security::Security::new(Module::Controls.connect().await?),
                controls.clone(),
                ledger.clone(),
            ))
            .merge(assisted::router(
                identity.clone(),
                bank_controls::assisted::Assisted::new(Module::Controls.connect().await?),
                ledger.clone(),
                controls.clone(),
            ))
            .merge(partners::router(
                identity.clone(),
                bank_identity::consents::Partners::new(Module::Identity.connect().await?),
                ledger.clone(),
                controls.clone(),
                remote::PaymentsView::new(service, payments).await?,
            ))
            .merge(administration::router(
                identity.clone(),
                controls.clone(),
                ledger,
                remote::TermsPublisher::new(service).await?,
            ))
            .merge(approvals::router(identity.clone(), controls.clone()))
            .merge(cases::router(
                identity.clone(),
                bank_controls::cases::Cases::new(checks.pool.clone()),
            )?)
            .merge(providers::router(checks.clone()))
            .merge(internal::controls(identity.clone(), controls, checks)?);
    }
    if service.runs(Service::Onboarding) {
        let journeys = journeys().await?;
        app = app
            .merge(journeys::router(identity.clone(), journeys.clone()))
            .merge(servicing::router(identity.clone(), journeys))
            .merge(operations::router(
                identity.clone(),
                bank_platform::operations::Operations::new(Module::Platform.connect().await?),
            ));
    }
    if service.runs(Service::Ledger) {
        // P5 step 9E: controls in process only where this process may hold controls' role.
        let controls = bank_controls::authority::Authority::new(service).await?;
        let core = core().await?;
        app = app
            .merge(accounts::router(
                identity.clone(),
                core.clone(),
                controls.clone(),
            ))
            .merge(consumer::router(
                identity.clone(),
                core.clone(),
                bank_controls::ledger_port::LedgerControls::new(service, identity.clone()).await?,
            ))
            .merge(delegations::router(
                identity.clone(),
                core.clone(),
                controls.clone(),
            ))
            .merge(internal::ledger(
                identity.clone(),
                core,
                controls.clone(),
                bank_core::consent_facts::ConsentFacts::new(service).await?,
            ));
    }
    if service.runs(Service::Documents) {
        // Decoupled (P5): controls and the ledger through their internal APIs.
        let authority = bank_controls::authority::Authority::new(service).await?;
        app = app
            .merge(terms::router(bank_documents::Terms::new(
                Module::Documents.connect().await?,
            )))
            .merge(periodic_offers::router(
                identity.clone(),
                bank_core::documents_port::DocumentsLedger::new(service).await?,
                bank_documents::Terms::new(Module::Documents.connect().await?),
                authority.clone(),
            ))
            .merge(documents::router(
                identity.clone(),
                bank_documents::statements::Records::new(
                    Module::Documents.connect().await?,
                    bank_core::reads::LedgerReads::new(service).await?,
                ),
                authority.clone(),
                remote::PersonalData::new(service)?,
            ))
            .merge(internal::documents(
                identity.clone(),
                bank_documents::Terms::new(Module::Documents.connect().await?),
                remote::Ledger::new(service).await?,
                authority,
            ));
    }
    if service.runs(Service::Data) {
        // Decoupled (P5): controls through its internal API.
        let controls = bank_controls::authority::Authority::new(service).await?;
        app = app
            .merge(analytics::router(
                identity.clone(),
                bank_data::analytics::Warehouse::new(Module::Data.connect().await?),
                controls.clone(),
                bank_core::reads::LedgerReads::new(service).await?,
                bank_data::outcomes::KpiSources::new(service)?,
            ))
            .merge(audiences::router(
                identity.clone(),
                bank_data::audience::Audiences::new(Module::Data.connect().await?),
                bank_data::insights::Insights::new(Module::Data.connect().await?),
                controls.clone(),
            ))
            .merge(notifications::router(
                identity.clone(),
                bank_data::alerts::Alerts::new(Module::Data.connect().await?),
                controls.clone(),
                bank_data::quality::QualitySources::new(service).await?,
            ))
            .merge(internal::data(
                identity.clone(),
                bank_data::alerts::Alerts::new(Module::Data.connect().await?),
            ));
    }
    if service.runs(Service::Payments) {
        let payments = payments().await?;
        app = app
            .merge(atm::router(identity.clone(), payments.clone()))
            .merge(batch::router(identity.clone(), payments.clone()))
            .merge(routing::router(identity.clone(), payments.clone()))
            .merge(payments::router(identity.clone(), payments.clone()))
            .merge(internal::payments(identity.clone(), payments));
    }
    if service.runs(Service::Finance) {
        let finance = bank_finance::local().await?;
        app = app
            .merge(liquidity::router(identity.clone(), finance.clone()))
            .merge(finance::router(identity.clone(), finance));
    }
    let app = app
        .route(
            "/openapi.json",
            axum::routing::get(|| async {
                axum::Json(
                    serde_json::from_str::<serde_json::Value>(include_str!(
                        "../../../contracts/openapi/implemented.json"
                    ))
                    .expect("validated OpenAPI"),
                )
            }),
        )
        .fallback(|| async { axum::http::StatusCode::NOT_FOUND })
        .method_not_allowed_fallback(|| async { axum::http::StatusCode::METHOD_NOT_ALLOWED })
        .layer(axum::middleware::from_fn_with_state(
            gateway,
            ingress::boundary,
        ));
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    Ok(())
}

/// WP-29 protected runtime configuration: a configured secret file that is unreadable or malformed stops
/// startup instead of failing later inside a request. Values are never logged.
fn validate_secret_files() -> anyhow::Result<()> {
    if std::env::var("BANK_SESSION_KEYS_FILE").is_ok() {
        bank_identity::seal::KeyRing::load()
            .map_err(|e| anyhow::anyhow!("BANK_SESSION_KEYS_FILE: {e}"))?;
    }
    for (name, minimum) in [
        ("BANK_IDENTITY_ADMIN_SECRET_FILE", 16),
        ("BANK_METRICS_TOKEN_FILE", 32),
    ] {
        if let Ok(path) = std::env::var(name) {
            let value = std::fs::read_to_string(&path)
                .map_err(|_| anyhow::anyhow!("{name} is unreadable"))?;
            anyhow::ensure!(
                value.trim().len() >= minimum,
                "{name} must hold at least {minimum} characters"
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(&path)?.permissions().mode() & 0o077;
                anyhow::ensure!(mode == 0, "{name} must not be readable by group or others");
            }
        }
    }
    Ok(())
}
