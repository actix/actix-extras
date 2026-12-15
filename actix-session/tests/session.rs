use actix_session::{Session, SessionExt, SessionStatus};
use actix_web::{test, HttpResponse};
use serde_json::Value;

#[tokio::test(flavor = "local")]
async fn standalone_session() {
    let session = Session::new();

    assert_eq!(session.status(), SessionStatus::Unchanged);
    assert!(session.entries().is_empty());

    session.insert("key", "value").unwrap();

    assert_eq!(session.status(), SessionStatus::Changed);
    assert_eq!(
        session.get::<String>("key").unwrap().as_deref(),
        Some("value")
    );
}

#[tokio::test(flavor = "local")]
async fn default_session() {
    let session = Session::default();

    assert_eq!(session.status(), SessionStatus::Unchanged);
    assert!(session.entries().is_empty());
}

#[tokio::test(flavor = "local")]
async fn session() {
    let req = test::TestRequest::default().to_srv_request();
    let session = req.get_session();
    session.insert("key", "value").unwrap();
    let res = session.get::<String>("key").unwrap();
    assert_eq!(res, Some("value".to_string()));

    session.insert("key2", "value2").unwrap();
    session.remove("key");

    let res = req.into_response(HttpResponse::Ok().finish());
    let state: Vec<_> = res.get_session().entries().clone().into_iter().collect();
    assert_eq!(
        state.as_slice(),
        [("key2".to_string(), Value::from("value2"))]
    );
}

#[tokio::test(flavor = "local")]
async fn get_session() {
    let req = test::TestRequest::default().to_srv_request();

    let session = req.get_session();
    session.insert("key", true).unwrap();
    let res = session.get("key").unwrap();
    assert_eq!(res, Some(true));
}

#[tokio::test(flavor = "local")]
async fn get_session_from_request_head() {
    let req = test::TestRequest::default().to_srv_request();

    let session = req.get_session();
    session.insert("key", 10).unwrap();
    let res = session.get::<u32>("key").unwrap();
    assert_eq!(res, Some(10));
}

#[tokio::test(flavor = "local")]
async fn purge_session() {
    let req = test::TestRequest::default().to_srv_request();
    let session = req.get_session();
    assert_eq!(session.status(), SessionStatus::Unchanged);
    session.purge();
    assert_eq!(session.status(), SessionStatus::Purged);
}

#[tokio::test(flavor = "local")]
async fn renew_session() {
    let req = test::TestRequest::default().to_srv_request();
    let session = req.get_session();
    assert_eq!(session.status(), SessionStatus::Unchanged);
    session.renew();
    assert_eq!(session.status(), SessionStatus::Renewed);
}

#[tokio::test(flavor = "local")]
async fn session_entries() {
    let req = test::TestRequest::default().to_srv_request();
    let session = req.get_session();
    session.insert("test_str", "val").unwrap();
    session.insert("test_str", 1).unwrap();
    let map = session.entries();
    map.contains_key("test_str");
    map.contains_key("test_num");
}

#[tokio::test(flavor = "local")]
async fn session_contains_key() {
    let req = test::TestRequest::default().to_srv_request();
    let session = req.get_session();
    session.insert("test_str", "val").unwrap();
    session.insert("test_str", 1).unwrap();
    assert!(session.contains_key("test_str"));
    assert!(!session.contains_key("test_num"));
}

#[tokio::test(flavor = "local")]
async fn insert_session_after_renew() {
    let session = test::TestRequest::default().to_srv_request().get_session();

    session.insert("test_val", "val").unwrap();
    assert_eq!(session.status(), SessionStatus::Changed);

    session.renew();
    assert_eq!(session.status(), SessionStatus::Renewed);

    session.insert("test_val1", "val1").unwrap();
    assert_eq!(session.status(), SessionStatus::Renewed);
}

#[tokio::test(flavor = "local")]
async fn update_session() {
    let session = test::TestRequest::default().to_srv_request().get_session();

    session.update("test_val", |c: u32| c + 1).unwrap();
    assert_eq!(session.status(), SessionStatus::Unchanged);

    session.insert("test_val", 0).unwrap();
    assert_eq!(session.status(), SessionStatus::Changed);

    session.update("test_val", |c: u32| c + 1).unwrap();
    assert_eq!(session.get("test_val").unwrap(), Some(1));

    session.update("test_val", |c: u32| c + 1).unwrap();
    assert_eq!(session.get("test_val").unwrap(), Some(2));
}

#[tokio::test(flavor = "local")]
async fn update_or_session() {
    let session = test::TestRequest::default().to_srv_request().get_session();

    session.update_or("test_val", 1, |c: u32| c + 1).unwrap();
    assert_eq!(session.status(), SessionStatus::Changed);
    assert_eq!(session.get("test_val").unwrap(), Some(1));

    session.update_or("test_val", 1, |c: u32| c + 1).unwrap();
    assert_eq!(session.get("test_val").unwrap(), Some(2));
}

#[tokio::test(flavor = "local")]
async fn remove_as_reports_types_without_session_values() {
    use std::{fmt, sync::mpsc};

    use tracing::{field::Field, Event, Subscriber};
    use tracing_subscriber::{layer::Context, prelude::*};

    struct Capture(mpsc::Sender<String>);

    impl<S: Subscriber> tracing_subscriber::Layer<S> for Capture {
        fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
            event.record(&mut |field: &Field, value: &dyn fmt::Debug| {
                let text = format!("{value:?}");
                assert!(!text.contains("private"));

                if field.name() == "error" {
                    self.0.send(text).unwrap();
                }
            });
        }
    }

    #[derive(Debug, serde::Deserialize)]
    #[serde(try_from = "String")]
    struct Reject;

    impl TryFrom<String> for Reject {
        type Error = String;

        fn try_from(value: String) -> Result<Self, Self::Error> {
            Err(format!("Rejected {value}"))
        }
    }

    let (tx, rx) = mpsc::channel();
    let subscriber = tracing_subscriber::registry().with(Capture(tx));

    tracing::subscriber::with_default(subscriber, || {
        let session = Session::new();
        session.insert("custom", "private").unwrap();
        session.insert("nested", ["private"]).unwrap();
        session.insert("scalar", "private").unwrap();

        assert!(session.remove_as::<Reject>("custom").unwrap().is_err());
        assert!(session.remove_as::<Vec<u64>>("nested").unwrap().is_err());
        assert_eq!(
            session.remove_as::<u64>("scalar"),
            Some(Err(Value::from("private")))
        );
        assert!(session.entries().is_empty());
    });

    let errors = rx.try_iter().collect::<Vec<_>>();
    assert_eq!(errors.len(), 3);
    assert!(errors[0].contains("string") && errors[0].ends_with("Reject"));
    assert!(errors[1].contains("array") && errors[1].ends_with("Vec<u64>"));
    assert_eq!(errors[2], "Failed to deserialize JSON string as u64");
}

#[tokio::test(flavor = "local")]
async fn remove_session_after_renew() {
    let session = test::TestRequest::default().to_srv_request().get_session();

    session.insert("test_val", "val").unwrap();
    session.remove("test_val").unwrap();
    assert_eq!(session.status(), SessionStatus::Changed);

    session.renew();
    session.insert("test_val", "val").unwrap();
    session.remove("test_val").unwrap();
    assert_eq!(session.status(), SessionStatus::Renewed);
}

#[tokio::test(flavor = "local")]
async fn clear_session_after_renew() {
    let session = test::TestRequest::default().to_srv_request().get_session();

    session.clear();
    assert_eq!(session.status(), SessionStatus::Changed);

    session.renew();
    assert_eq!(session.status(), SessionStatus::Renewed);

    session.clear();
    assert_eq!(session.status(), SessionStatus::Renewed);
}
