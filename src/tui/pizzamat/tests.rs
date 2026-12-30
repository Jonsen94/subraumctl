use super::*;
use crate::{
    cli::TuiView,
    tui::{
        TuiOptions,
        testing::{self, Harness, press},
    },
};

fn app() -> (App, UnboundedReceiver<Request>) {
    let Harness { app, pizzamat, .. } = testing::harness(TuiOptions {
        pizzamat: Options {
            user: "alice".into(),
            ..Options::default()
        },
        dry_run: true,
        ..testing::options(TuiView::Pizzamat)
    });
    (app, pizzamat)
}

fn choose(app: &mut App, operation: Operation) {
    app.pizzamat.focus = Operation::ALL
        .iter()
        .position(|op| *op == operation)
        .unwrap()
        + 1;
    press(app, KeyCode::Enter);
}

fn screen(app: &mut App) -> String {
    testing::screen(app, 80, 24)
}

#[test]
fn food_input_accepts_global_keys_and_submits_with_safe_mode_on() {
    let (mut app, mut rx) = app();
    choose(&mut app, Operation::Add);
    for ch in "Quattro q [S] ? cdr".chars() {
        press(&mut app, KeyCode::Char(ch));
    }
    assert!(!app.should_quit);
    assert!(screen(&mut app).contains("Quattro q [S] ? cdr"));
    press(&mut app, KeyCode::Enter);
    assert!(app.safe_mode);
    assert!(app.popup.is_none());
    let request = rx.try_recv().unwrap();
    assert_eq!(request.args, "Quattro q [S] ? cdr");
    assert_eq!(request.user, "alice");
    assert!(app.pizzamat.busy);
    // A command issued while busy waits for the worker instead of vanishing.
    choose(&mut app, Operation::Clear);
    assert!(rx.try_recv().is_err());
    assert!(screen(&mut app).contains("queued"));
    app.handle_pizzamat_event(Event {
        request,
        result: Ok("Your order".into()),
    });
    assert_eq!(app.pizzamat.response, "Your order");
    assert_eq!(rx.try_recv().unwrap().operation, Operation::Clear);
    assert!(app.pizzamat.busy);
}

#[test]
fn dry_run_reads_work_without_mqtt_and_cancelled_forms_do_not_send() {
    let (mut app, mut rx) = app();
    choose(&mut app, Operation::ServiceAdd);
    press(&mut app, KeyCode::Char('x'));
    press(&mut app, KeyCode::Enter);
    assert!(screen(&mut app).contains("Display name"));
    press(&mut app, KeyCode::Esc);
    assert!(app.text_input.is_none());
    assert!(rx.try_recv().is_err());
    choose(&mut app, Operation::List);
    assert!(app.popup.is_none());
    assert_eq!(rx.try_recv().unwrap().operation, Operation::List);
}

#[test]
fn live_requests_work_without_mqtt() {
    for operation in [Operation::List, Operation::Clear] {
        let (mut app, mut rx) = app();
        app.options.dry_run = false;
        assert!(!app.connection.is_connected());
        choose(&mut app, operation);
        assert!(app.popup.is_none());
        assert_eq!(rx.try_recv().unwrap().operation, operation);
        assert!(app.pizzamat.busy);
    }
}

#[test]
fn safe_mode_confirms_only_destructive_pizzamat_operations() {
    for safe_mode in [true, false] {
        for operation in Operation::ALL {
            let (mut app, mut rx) = app();
            app.safe_mode = safe_mode;
            choose(&mut app, operation);
            for _ in operation.fields() {
                press(&mut app, KeyCode::Char('x'));
                press(&mut app, KeyCode::Enter);
            }
            let destructive = matches!(operation, Operation::Reset | Operation::ServiceRemove);
            if safe_mode && destructive {
                // Cancel is the default; nothing is sent until confirmed.
                assert!(app.popup.is_some(), "{operation:?}");
                assert!(rx.try_recv().is_err());
                press(&mut app, KeyCode::Char('y'));
            }
            assert!(app.popup.is_none(), "{operation:?}");
            assert_eq!(rx.try_recv().unwrap().operation, operation);
        }
    }
}

#[test]
fn missing_identity_is_actionable_and_response_renders_at_minimum_size() {
    let (mut app, mut rx) = app();
    app.options.pizzamat.user.clear();
    choose(&mut app, Operation::Clear);
    assert!(app.status.as_ref().unwrap().text.contains("identity"));
    assert!(rx.try_recv().is_err());
    app.pizzamat.focus = 0;
    press(&mut app, KeyCode::Enter);
    for ch in "Quinn".chars() {
        press(&mut app, KeyCode::Char(ch));
    }
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.options.pizzamat.user, "Quinn");
    app.pizzamat.response = "Quinn: Margherita".into();
    assert!(screen(&mut app).contains("Quinn: Margherita"));
}
