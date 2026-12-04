//! Domain service catalogue (ADR 0003, P5): the single source for each deployable's name, ports, owned modules
//! (outbox relay) and job kinds. bank-api, bank-worker and api-router read it; contracts.py assigns every OpenAPI path
//! to one of these services. `All` keeps the co-located deployment for suites that start one process.
use crate::database::Module;
use anyhow::{Result, bail};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Service {
    All,
    Controls,
    Onboarding,
    Ledger,
    Documents,
    Data,
    Payments,
    Finance,
}

impl Service {
    pub const DOMAIN: [Service; 7] = [
        Service::Controls,
        Service::Onboarding,
        Service::Ledger,
        Service::Documents,
        Service::Data,
        Service::Payments,
        Service::Finance,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Service::All => "all",
            Service::Controls => "controls",
            Service::Onboarding => "onboarding",
            Service::Ledger => "ledger",
            Service::Documents => "documents",
            Service::Data => "data",
            Service::Payments => "payments",
            Service::Finance => "finance",
        }
    }

    /// Process name used in logs and health responses.
    pub fn deployable(self) -> &'static str {
        match self {
            Service::All => "bank-api",
            Service::Controls => "controls-service",
            Service::Onboarding => "onboarding-service",
            Service::Ledger => "ledger-service",
            Service::Documents => "documents-service",
            Service::Data => "data-service",
            Service::Payments => "payments-service",
            Service::Finance => "finance-service",
        }
    }

    pub fn parse(value: &str) -> Result<Service> {
        if value == "all" {
            return Ok(Service::All);
        }
        match Service::DOMAIN.into_iter().find(|s| s.name() == value) {
            Some(service) => Ok(service),
            None => bail!("BANK_SERVICE must be all or one of the domain services"),
        }
    }

    /// `BANK_SERVICE` (default `all`).
    pub fn from_env() -> Result<Service> {
        Service::parse(&std::env::var("BANK_SERVICE").unwrap_or_else(|_| "all".into()))
    }

    /// True when this deployable runs `other`'s routes or jobs.
    pub fn runs(self, other: Service) -> bool {
        self == Service::All || self == other
    }

    fn index(self) -> u16 {
        Service::DOMAIN.iter().position(|s| *s == self).unwrap_or(0) as u16
    }

    /// Default API port: controls 4201 … finance 4207.
    pub fn api_port(self) -> u16 {
        if self == Service::All {
            4180
        } else {
            4201 + self.index()
        }
    }

    /// Default worker health port: controls 4211 … finance 4217.
    pub fn worker_port(self) -> u16 {
        if self == Service::All {
            4181
        } else {
            4211 + self.index()
        }
    }

    /// Modules whose transactional outbox this service's worker relays.
    pub fn modules(self) -> Vec<Module> {
        match self {
            Service::All => vec![
                Module::Platform,
                Module::Identity,
                Module::Core,
                Module::Controls,
                Module::Journeys,
                Module::Payments,
                Module::Finance,
                Module::Documents,
                Module::Data,
                Module::Simulator,
            ],
            Service::Controls => vec![Module::Identity, Module::Controls],
            Service::Onboarding => vec![Module::Platform, Module::Journeys],
            Service::Ledger => vec![Module::Core],
            Service::Documents => vec![Module::Documents],
            Service::Data => vec![Module::Data],
            Service::Payments => vec![Module::Payments, Module::Simulator],
            Service::Finance => vec![Module::Finance],
        }
    }

    /// Services whose data is decoupled (P5 later steps): their processes may connect only to their own modules and the
    /// shared platform runtime (the job queue, operation status and ingress quotas). Everything else they need comes
    /// from the owning service's internal API (`bank_identity::internal`). Grows one service per extraction.
    pub const DECOUPLED: [Service; 7] = [
        Service::Controls,
        Service::Documents,
        Service::Data,
        Service::Onboarding,
        Service::Finance,
        Service::Payments,
        Service::Ledger,
    ];

    pub fn decoupled(self) -> bool {
        Service::DECOUPLED.contains(&self)
    }

    /// Whether this deployable may open a pool for `module`. The co-located `all` process and services not yet
    /// decoupled may open any.
    pub fn may_use(self, module: Module) -> bool {
        !self.decoupled() || module == Module::Platform || self.modules().contains(&module)
    }

    /// Durable job kinds this service's worker claims (`None` = every kind).
    pub fn job_kinds(self) -> Option<Vec<String>> {
        let kinds: &[&str] = match self {
            Service::All => return None,
            Service::Controls => &["platform.probe"],
            Service::Onboarding => &["journey.onboard", "profile.contact"],
            Service::Ledger | Service::Documents | Service::Data => &[],
            Service::Payments => &["payment.execute", "payment.recover", "credit.allocate"],
            Service::Finance => &["finance.periodic", "finance.export"],
        };
        Some(kinds.iter().map(|k| (*k).to_owned()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_module_is_relayed_by_exactly_one_domain_service() {
        let mut seen = HashSet::new();
        for service in Service::DOMAIN {
            for module in service.modules() {
                assert!(
                    seen.insert(module.name()),
                    "{} relayed twice",
                    module.name()
                );
            }
        }
        let all: HashSet<_> = Service::All.modules().iter().map(|m| m.name()).collect();
        assert_eq!(seen, all);
    }

    #[test]
    fn decoupled_services_use_only_their_own_modules_and_the_platform_runtime() {
        assert!(Service::All.may_use(Module::Core));
        assert!(Service::Controls.may_use(Module::Controls));
        assert!(Service::Controls.may_use(Module::Identity));
        assert!(Service::Controls.may_use(Module::Platform));
        for foreign in [
            Module::Core,
            Module::Journeys,
            Module::Payments,
            Module::Finance,
            Module::Data,
        ] {
            assert!(!Service::Controls.may_use(foreign), "{}", foreign.name());
        }
        assert!(Service::Documents.may_use(Module::Documents));
        assert!(Service::Documents.may_use(Module::Platform));
        for foreign in [
            Module::Identity,
            Module::Controls,
            Module::Core,
            Module::Journeys,
            Module::Data,
        ] {
            assert!(!Service::Documents.may_use(foreign), "{}", foreign.name());
        }
        assert!(Service::Data.may_use(Module::Data));
        assert!(Service::Data.may_use(Module::Platform));
        for foreign in [
            Module::Identity,
            Module::Controls,
            Module::Core,
            Module::Documents,
            Module::Payments,
        ] {
            assert!(!Service::Data.may_use(foreign), "{}", foreign.name());
        }
        assert!(Service::Onboarding.may_use(Module::Journeys));
        assert!(Service::Onboarding.may_use(Module::Platform));
        for foreign in [
            Module::Identity,
            Module::Controls,
            Module::Core,
            Module::Documents,
            Module::Data,
        ] {
            assert!(!Service::Onboarding.may_use(foreign), "{}", foreign.name());
        }
        assert!(Service::Finance.may_use(Module::Finance));
        assert!(Service::Finance.may_use(Module::Platform));
        for foreign in [
            Module::Identity,
            Module::Controls,
            Module::Core,
            Module::Payments,
            Module::Data,
        ] {
            assert!(!Service::Finance.may_use(foreign), "{}", foreign.name());
        }
        assert!(Service::Payments.may_use(Module::Payments));
        assert!(Service::Payments.may_use(Module::Platform));
        for foreign in [
            Module::Identity,
            Module::Controls,
            Module::Core,
            Module::Finance,
            Module::Data,
        ] {
            assert!(!Service::Payments.may_use(foreign), "{}", foreign.name());
        }
        assert!(Service::Ledger.may_use(Module::Core));
        assert!(Service::Ledger.may_use(Module::Platform));
        for foreign in [
            Module::Identity,
            Module::Controls,
            Module::Journeys,
            Module::Payments,
            Module::Finance,
            Module::Documents,
            Module::Data,
        ] {
            assert!(!Service::Ledger.may_use(foreign), "{}", foreign.name());
        }
        // Every domain service is decoupled; only the co-located process may open every module.
        assert!(Service::DOMAIN.iter().all(|s| s.decoupled()));
    }

    #[test]
    fn job_kinds_do_not_overlap_and_ports_are_distinct() {
        let mut kinds = HashSet::new();
        let mut ports = HashSet::new();
        for service in Service::DOMAIN {
            for kind in service.job_kinds().unwrap() {
                assert!(kinds.insert(kind.clone()), "{kind} claimed twice");
            }
            assert!(ports.insert(service.api_port()));
            assert!(ports.insert(service.worker_port()));
            assert_eq!(Service::parse(service.name()).unwrap(), service);
        }
        assert!(Service::parse("nope").is_err());
        assert_eq!(Service::All.api_port(), 4180);
    }
}
