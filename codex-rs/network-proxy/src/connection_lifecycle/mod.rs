mod arrivals;
mod listeners;
mod scope;
mod service;

pub(crate) use arrivals::Arrivals;
pub(crate) use arrivals::OpenConnection;
pub(crate) use arrivals::take_unnamed;
pub(crate) use listeners::ProxyListeners;
#[cfg(test)]
pub(crate) use scope::ConnectionLifecycle;
pub(crate) use service::CancelOnShutdown;

#[cfg(test)]
#[path = "lifecycle_tests.rs"]
mod tests;
