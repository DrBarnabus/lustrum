use std::{sync::Arc, thread};

use futures_lite::future::{Boxed, block_on};
use jiff::civil::date;
use lustrum_model::{DateRange, Dimension, Filter, ReportRequest};
use lustrum_protocol::{Request, ServiceError};

use super::link::{Connector, Link};

pub(super) type Connecting = Boxed<Result<Arc<dyn Link>, ServiceError>>;

/// The first attempt to connect, which goes on while GPUI starts, so that the analytics get ready meanwhile.
pub struct EarlyConnection(pub(super) Connecting);

impl EarlyConnection {
    /// `None` if the app has to connect later instead, as it does whenever the connection is lost.
    pub fn begin(connector: &Connector) -> Option<Self> {
        // There, GPUI relies on being the only thread while it starts, and only then says whether there is a display.
        if cfg!(target_os = "linux") {
            return None;
        }
        Self::on_a_thread(connector)
    }

    fn on_a_thread(connector: &Connector) -> Option<Self> {
        let (sender, connected) = async_channel::bounded(1);
        let connecting = connect(connector);
        let thread = thread::Builder::new().name("early connection".to_owned());
        thread
            .spawn(move || {
                // Nobody waits for it any more if the app has ended.
                let _ = sender.try_send(block_on(connecting));
            })
            .ok()?;
        let connector = connector.clone();
        Some(Self(Box::pin(async move {
            match connected.recv().await {
                Ok(result) => result,
                Err(_) => connect(&connector).await,
            }
        })))
    }
}

/// Connects, and asks a first question, which starts the analytics. They would otherwise wait for the first page.
pub(super) fn connect(connector: &Connector) -> Connecting {
    let connecting = connector();
    Box::pin(async move {
        let link = connecting.await?;
        drop(link.ask(Request::Report(cheapest_report()), "analytics"));
        Ok(link)
    })
}

/// Lustrum has no data from that day.
fn cheapest_report() -> ReportRequest {
    let day = Some(date(2000, 1, 1));
    ReportRequest {
        filter: Filter::new("UTC", DateRange { first: day, last: day }),
        by: Dimension::Day,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        mpsc,
    };

    use super::*;
    use crate::data::stand_in::StandIn;

    #[test]
    fn it_connects_and_wakes_the_analytics_before_anybody_waits_for_it() {
        let service = StandIn::default();
        let connector = service.surroundings().connector;
        let (sender, connected) = mpsc::channel();
        let told: Connector = Arc::new(move || {
            let (connecting, sender) = (connector(), sender.clone());
            Box::pin(async move {
                let link = connecting.await;
                sender.send(()).unwrap();
                link
            })
        });

        let early = EarlyConnection::on_a_thread(&told).unwrap();
        connected.recv().unwrap();

        assert!(block_on(early.0).is_ok());
        assert_eq!(service.attempts(), 1);
        assert_eq!(service.slots(), ["analytics"]);
    }

    #[test]
    fn a_failure_is_passed_on_without_another_attempt() {
        let service = StandIn::default();
        service.go_away();
        let early = EarlyConnection::on_a_thread(&service.surroundings().connector).unwrap();

        assert!(matches!(block_on(early.0), Err(ServiceError::Unreachable)));
        assert_eq!(service.attempts(), 1);
    }

    #[test]
    fn it_is_tried_again_if_its_thread_does_not_finish() {
        let service = StandIn::default();
        let connector = service.surroundings().connector;
        let attempts = AtomicUsize::new(0);
        let failing_once: Connector = Arc::new(move || {
            let is_first = attempts.fetch_add(1, Relaxed) == 0;
            let connecting = connector();
            Box::pin(async move {
                assert!(!is_first, "the first attempt panics");
                connecting.await
            })
        });
        let early = EarlyConnection::on_a_thread(&failing_once).unwrap();

        assert!(block_on(early.0).is_ok());
        assert_eq!(service.slots(), ["analytics"]);
    }
}
