use std::{
    future,
    sync::{Arc, OnceLock},
};

use futures_lite::{Stream, future::Boxed, stream};
use lustrum_model::LiveUpdate;
use lustrum_protocol::{Answer, Changes, Client, ClientError, Fresh, Freshness, Live, Request, Service, ServiceError};

pub type Answering = Boxed<Result<Fresh<Answer>, ClientError>>;
/// Nothing comes after an error.
pub type Told<T> = stream::Boxed<Result<T, ClientError>>;

/// A connection to the service, or whatever stands in for it in tests and pictures.
pub trait Link: Send + Sync {
    /// Of the service, whose protocol is always the app's own.
    fn program_version(&self) -> String;

    /// Asks at once, even if nobody waits for the answer. A later request in the same slot takes the place of this one.
    fn ask(&self, request: Request, slot: &str) -> Answering;

    /// The first one comes at once, and says how fresh the data is now.
    fn changes(&self) -> Told<Freshness>;

    /// The first one has every session that is running. Dropping it lets the service rest.
    fn live(&self) -> Told<LiveUpdate>;
}

/// Connects to the service, and starts it if need be. It may take as long as it wants, but not on the UI thread.
pub type Connector = Arc<dyn Fn() -> Boxed<Result<Arc<dyn Link>, ServiceError>> + Send + Sync>;

pub fn own_service() -> Connector {
    let find = Arc::new(until_found(Service::find));
    Arc::new(move || {
        let find = Arc::clone(&find);
        Box::pin(async move {
            let client = find()?.connect()?;
            Ok(Arc::new(client) as Arc<dyn Link>)
        })
    })
}

/// Looks only until something is found. On Linux, a program that is moved away while it runs would otherwise look for
/// the service where an upgrade or a removal has put the old one.
fn until_found<T: Clone, E>(find: impl Fn() -> Result<T, E>) -> impl Fn() -> Result<T, E> {
    let found = OnceLock::new();
    move || {
        if let Some(found) = found.get() {
            return Ok(T::clone(found));
        }
        let new = find()?;
        Ok(found.get_or_init(|| new).clone())
    }
}

impl Link for Client {
    fn program_version(&self) -> String {
        self.service().program_version.clone()
    }

    fn ask(&self, request: Request, slot: &str) -> Answering {
        match Self::ask(self, request, Some(slot)) {
            Ok(pending) => Box::pin(pending.wait_async()),
            Err(error) => Box::pin(future::ready(Err(error))),
        }
    }

    fn changes(&self) -> Told<Freshness> {
        let next = |changes: Changes| async move { (changes.next_async().await, changes) };
        Box::pin(until_an_error(self.subscribe_to_changes(), next))
    }

    fn live(&self) -> Told<LiveUpdate> {
        let next = |live: Live| async move { (live.next_async().await, live) };
        Box::pin(until_an_error(self.subscribe_to_live(), next))
    }
}

fn until_an_error<S, T, N>(
    subscription: Result<S, ClientError>,
    next: impl Fn(S) -> N + Clone,
) -> impl Stream<Item = Result<T, ClientError>>
where
    N: Future<Output = (Result<T, ClientError>, S)>,
{
    stream::unfold(Some(subscription), move |subscription| {
        let next = next.clone();
        async move {
            match subscription? {
                Ok(subscription) => {
                    let (told, subscription) = next(subscription).await;
                    let rest = told.is_ok().then_some(Ok(subscription));
                    Some((told, rest))
                }
                Err(error) => Some((Err(error), None)),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn what_was_found_is_kept_but_a_failure_is_not() {
        let answers = Cell::new([Err("not yet"), Ok("installed"), Ok("moved away")].into_iter());
        let find = until_found(|| {
            let mut left = answers.take();
            let answer = left.next().unwrap();
            answers.set(left);
            answer
        });
        assert_eq!(find(), Err("not yet"));
        assert_eq!(find(), Ok("installed"));
        assert_eq!(find(), Ok("installed"));
    }
}
