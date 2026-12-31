//! Serial HTTP account operations and cancellable payment forms, independent of MQTT.

use std::time::{Duration, Instant};

use crossterm::event::{Event as InputEvent, KeyCode, KeyEvent};
use eyre::{Result, ensure, eyre};
use ratatui::widgets::ListState;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tui_input::{Input, backend::crossterm::EventHandler};

use super::app::{App, Popup, Section, StatusKind};
use super::safe_mode::{ConfirmChoice, PendingCommand};
use super::traffic::{TrafficDirection, TrafficEntry, now_hms};
use subraumctl_strichliste::{
    Client, Options, Request, TRANSACTION_PAGE_SIZE, Transaction, TransactionPage, User,
    parse_amount, validate_amount,
};

pub const ACTIONS: [&str; 4] = ["Pay", "Add credit", "Send to another user", "Transactions"];
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(10);
/// The purchase rank pages through every user, so background polls read it
/// only this often. A manual refresh or an own booking reads it at once.
pub const RANK_INTERVAL: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Debug)]
pub enum Command {
    Refresh,
    RefreshAt(usize),
    /// Background refresh at a transaction offset: balance and transactions,
    /// and the rank only once it is due (see [`RANK_INTERVAL`]).
    Poll(usize),
    Transactions(usize),
    LoadRecipients,
    Book {
        request: Request,
        comment: String,
    },
    Send {
        recipient: User,
        amount: f64,
        comment: String,
    },
    /// Dry-run only: recipients are never loaded there, so the transfer is
    /// previewed with the name as typed.
    SendPreview {
        recipient: String,
        amount: f64,
        comment: String,
    },
}

impl Command {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Book { request, .. } => {
                ensure!(request.value()?.is_some(), "expected pay or add")
            }
            Self::Send { amount, .. } | Self::SendPreview { amount, .. } => {
                validate_amount(*amount)?;
            }
            Self::LoadRecipients
            | Self::Refresh
            | Self::RefreshAt(_)
            | Self::Poll(_)
            | Self::Transactions(_) => {}
        }
        Ok(())
    }

    pub fn preview_lines(&self) -> Vec<String> {
        match self {
            Self::Refresh | Self::RefreshAt(_) => {
                vec!["Read your balance, purchase rank and recent transactions".into()]
            }
            Self::Poll(_) => vec!["Read your balance and recent transactions".into()],
            Self::Transactions(offset) => vec![format!(
                "Read {TRANSACTION_PAGE_SIZE} transactions at offset {offset}"
            )],
            Self::LoadRecipients => vec!["Load recipients for live search".into()],
            Self::Book { request, comment } => vec![
                match request {
                    Request::Pay(amount) => format!("Pay {amount} EUR from your balance"),
                    Request::Add(amount) => format!("Add {amount} EUR to your balance"),
                    _ => "Invalid booking".into(),
                },
                format!("Comment: {}", comment.escape_debug()),
            ],
            Self::Send {
                recipient,
                amount,
                comment,
            } => vec![
                format!(
                    "Send {amount} EUR to {} (id {})",
                    recipient.name.escape_debug(),
                    recipient.id
                ),
                format!("Comment: {}", comment.escape_debug()),
            ],
            Self::SendPreview {
                recipient,
                amount,
                comment,
            } => vec![
                format!(
                    "Send {amount} EUR to {} (not looked up in dry-run)",
                    recipient.escape_debug()
                ),
                format!("Comment: {}", comment.escape_debug()),
            ],
        }
    }

    /// A payment, top-up or transfer, as opposed to a read.
    fn is_booking(&self) -> bool {
        matches!(
            self,
            Self::Book { .. } | Self::Send { .. } | Self::SendPreview { .. }
        )
    }

    /// Both are the same read, so the answer to `self` serves `other` too.
    fn same_read(&self, other: &Self) -> bool {
        match (self, other) {
            // A poll may skip the rank, which a refresh the user asked for reads.
            (Self::Poll(_), _) => false,
            (Self::Transactions(a), Self::Transactions(b)) => a == b,
            (Self::LoadRecipients, Self::LoadRecipients) => true,
            _ => self.is_refresh() && other.is_refresh(),
        }
    }

    fn is_refresh(&self) -> bool {
        matches!(self, Self::Refresh | Self::RefreshAt(_) | Self::Poll(_))
    }
}

pub enum Response {
    Account {
        balance: Result<f64, String>,
        /// From this refresh, or the last known rank where a poll skipped it.
        rank: Result<(u64, f64), String>,
        transactions: Result<TransactionPage, String>,
    },
    Transactions(TransactionPage),
    Recipients(Vec<User>),
    Submitted,
    DryRun,
}

pub struct Event {
    pub command: Command,
    pub result: Result<Response, String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Pay,
    Add,
    Send,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Search,
    Loading,
    Recipients,
    Amount,
    Comment,
}

pub struct Form {
    pub kind: Kind,
    pub step: Step,
    pub input: Input,
    pub amount: Option<f64>,
    pub recipient: Option<User>,
    /// Recipient name typed in dry-run, where no recipients are loaded.
    pub preview_recipient: Option<String>,
    pub all_recipients: Vec<User>,
    pub recipients: Vec<User>,
    pub selection: ListState,
}

impl Form {
    fn new(kind: Kind, dry_run: bool) -> Self {
        Self {
            kind,
            step: match kind {
                Kind::Send if dry_run => Step::Search,
                Kind::Send => Step::Loading,
                _ => Step::Amount,
            },
            input: Input::default(),
            amount: None,
            recipient: None,
            preview_recipient: None,
            all_recipients: Vec::new(),
            recipients: Vec::new(),
            selection: ListState::default(),
        }
    }

    fn filter_recipients(&mut self) {
        let query = self.input.value().trim().to_lowercase();
        self.recipients = self
            .all_recipients
            .iter()
            .filter(|user| user.name.to_lowercase().contains(&query))
            .cloned()
            .collect();
        self.selection = ListState::default();
        self.selection
            .select((!self.recipients.is_empty()).then_some(0));
    }

    /// The booking this form describes once amount and comment are entered.
    fn command(&self) -> Option<Command> {
        let amount = self.amount?;
        let comment = self.input.value().to_owned();
        Some(match self.kind {
            Kind::Pay => Command::Book {
                request: Request::Pay(amount),
                comment,
            },
            Kind::Add => Command::Book {
                request: Request::Add(amount),
                comment,
            },
            Kind::Send => match (&self.recipient, &self.preview_recipient) {
                (Some(recipient), _) => Command::Send {
                    recipient: recipient.clone(),
                    amount,
                    comment,
                },
                (None, Some(recipient)) => Command::SendPreview {
                    recipient: recipient.clone(),
                    amount,
                    comment,
                },
                (None, None) => return None,
            },
        })
    }

    pub fn title(&self) -> &'static str {
        match self.kind {
            Kind::Pay => "Pay",
            Kind::Add => "Add credit",
            Kind::Send => "Send",
        }
    }
}

impl State {
    /// A booking is with the worker or waiting for it.
    fn booking_pending(&self) -> bool {
        [&self.in_flight, &self.queued]
            .into_iter()
            .flatten()
            .any(Command::is_booking)
    }
}

#[derive(Default)]
pub struct State {
    pub tx: Option<UnboundedSender<Command>>,
    pub focus: usize,
    pub balance: Option<f64>,
    pub rank: Option<(u64, f64)>,
    pub balance_stale: bool,
    pub rank_stale: bool,
    pub transactions: Option<Vec<Transaction>>,
    pub transactions_stale: bool,
    pub show_transactions: bool,
    pub transaction_selection: ListState,
    pub transaction_offset: usize,
    pub transaction_total: Option<usize>,
    pub transaction_next: Option<usize>,
    pub transaction_previous: Vec<usize>,
    pub busy: bool,
    /// The latest user command issued while busy.
    pub queued: Option<Command>,
    /// What the worker is working on.
    pub in_flight: Option<Command>,
    /// The request in flight was issued by the user, not by the poll.
    pub announced: bool,
    pub last_refresh: Option<Instant>,
    pub full_precision: bool,
    pub message: String,
    pub error: Option<String>,
    pub form: Option<Form>,
}

/// What the worker keeps between commands: one HTTP client, so that every
/// request reuses its connection, and the last purchase rank.
struct Worker {
    options: Options,
    dry_run: bool,
    client: Option<Client>,
    /// Last rank read and when; cleared when it has to be read again.
    rank: Option<((u64, f64), Instant)>,
    rank_interval: Duration,
}

impl Worker {
    fn new(options: Options, dry_run: bool) -> Self {
        Self {
            options,
            dry_run,
            client: None,
            rank: None,
            rank_interval: RANK_INTERVAL,
        }
    }

    async fn execute(&mut self, command: &Command) -> Result<Response> {
        command.validate()?;
        if self.dry_run {
            return Ok(Response::DryRun);
        }
        let client = match &self.client {
            Some(client) => client,
            // Fails while no user is configured; nothing is kept then.
            None => self.client.insert(Client::new(self.options.clone())?),
        };
        match command {
            Command::Refresh | Command::RefreshAt(_) | Command::Poll(_) => {
                let offset = match command {
                    Command::RefreshAt(offset) | Command::Poll(offset) => *offset,
                    _ => 0,
                };
                let (balance, transactions) = match client.account_snapshot_at(offset).await {
                    Ok(account) => (
                        account.balance.map_err(|error| error.to_string()),
                        account.transactions.map_err(|error| error.to_string()),
                    ),
                    Err(error) => (Err(error.to_string()), Err(error.to_string())),
                };
                let known = self
                    .rank
                    .filter(|(_, at)| {
                        matches!(command, Command::Poll(_)) && at.elapsed() < self.rank_interval
                    })
                    .map(|(rank, _)| rank);
                let rank = match known {
                    Some(rank) => Ok(rank),
                    None => {
                        let rank = read_rank(client).await;
                        // A failed read is tried again with the next refresh.
                        self.rank = rank.as_ref().ok().map(|rank| (*rank, Instant::now()));
                        rank.map_err(|error| error.to_string())
                    }
                };
                Ok(Response::Account {
                    balance,
                    rank,
                    transactions,
                })
            }
            Command::Transactions(offset) => Ok(Response::Transactions(
                client.transactions(TRANSACTION_PAGE_SIZE, *offset).await?,
            )),
            Command::LoadRecipients => {
                let current = client.current_user().await?;
                let mut users: Vec<_> = client
                    .users()
                    .await?
                    .into_iter()
                    .filter(|user| user.id != current.id)
                    .collect();
                users.sort_by(|a, b| {
                    a.name
                        .to_lowercase()
                        .cmp(&b.name.to_lowercase())
                        .then(a.id.cmp(&b.id))
                });
                Ok(Response::Recipients(users))
            }
            Command::Book { request, comment } => {
                // Whatever the outcome, the booking may have moved the rank.
                self.rank = None;
                client.execute(request, comment).await?;
                Ok(Response::Submitted)
            }
            Command::Send {
                recipient,
                amount,
                comment,
            } => {
                self.rank = None;
                client.transfer(recipient, *amount, comment).await?;
                Ok(Response::Submitted)
            }
            Command::SendPreview { .. } => {
                Err(eyre!("transfer preview is only available in dry-run"))
            }
        }
    }
}

/// One command on a worker of its own.
#[cfg(test)]
async fn execute(options: Options, command: &Command, dry_run: bool) -> Result<Response> {
    Worker::new(options, dry_run).execute(command).await
}

async fn read_rank(client: &Client) -> Result<(u64, f64)> {
    let value = client.execute(&Request::Rank, "").await?;
    Ok((
        value["rank"]
            .as_u64()
            .ok_or_else(|| eyre!("missing rank"))?,
        value["weighted_count_of_purchases"]
            .as_f64()
            .ok_or_else(|| eyre!("missing purchase score"))?,
    ))
}

pub fn spawn_worker(
    options: Options,
    dry_run: bool,
    mut rx: UnboundedReceiver<Command>,
    tx: UnboundedSender<Event>,
) {
    tokio::spawn(async move {
        let mut worker = Worker::new(options, dry_run);
        while let Some(command) = rx.recv().await {
            let result = worker.execute(&command).await.map_err(|e| e.to_string());
            if tx.send(Event { command, result }).is_err() {
                break;
            }
        }
    });
}

impl App {
    pub(super) fn maybe_refresh_strichliste(&mut self) {
        if self.section == Section::Strichliste
            && self.options.connect
            && !self.strichliste.busy
            && self.strichliste.form.is_none()
            && self.popup.is_none()
            && self
                .strichliste
                .last_refresh
                .is_none_or(|at| at.elapsed() >= REFRESH_INTERVAL)
        {
            self.dispatch_strichliste(Command::Poll(self.strichliste.transaction_offset), false);
        }
    }

    /// `r`: read balance, rank and transactions now.
    pub(super) fn refresh_strichliste(&mut self) {
        self.send_strichliste(Command::Refresh);
    }

    pub(super) fn handle_strichliste_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Char('t') {
            self.strichliste.show_transactions = !self.strichliste.show_transactions;
            return;
        }
        if self.strichliste.show_transactions {
            let entries = self.strichliste.transactions.as_ref().map_or(0, Vec::len);
            let count = entries
                + usize::from(self.strichliste.transaction_next.is_some())
                + usize::from(!self.strichliste.transaction_previous.is_empty());
            let selected = self
                .strichliste
                .transaction_selection
                .selected()
                .unwrap_or(0);
            let index = match key.code {
                KeyCode::Up => selected.saturating_sub(1),
                KeyCode::Down => (selected + 1).min(count.saturating_sub(1)),
                KeyCode::PageUp => selected.saturating_sub(10),
                KeyCode::PageDown => (selected + 10).min(count.saturating_sub(1)),
                KeyCode::Home => 0,
                KeyCode::End => count.saturating_sub(1),
                _ => selected,
            };
            self.strichliste
                .transaction_selection
                .select((count > 0).then_some(index));
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => self.strichliste.show_transactions = false,
                KeyCode::Char('n') => {
                    if let Some(offset) = self.strichliste.transaction_next {
                        self.send_strichliste(Command::Transactions(offset));
                    }
                }
                KeyCode::Char('b') => {
                    if let Some(offset) = self.strichliste.transaction_previous.last().copied() {
                        self.send_strichliste(Command::Transactions(offset));
                    }
                }
                KeyCode::Char('p') => {
                    self.strichliste.full_precision = !self.strichliste.full_precision
                }
                KeyCode::Enter => {
                    if index >= entries {
                        let offset =
                            if index == entries && self.strichliste.transaction_next.is_some() {
                                self.strichliste.transaction_next
                            } else {
                                self.strichliste.transaction_previous.last().copied()
                            };
                        if let Some(offset) = offset {
                            self.send_strichliste(Command::Transactions(offset));
                        }
                        return;
                    }
                    if let Some(transaction) = self
                        .strichliste
                        .transactions
                        .as_ref()
                        .and_then(|items| items.get(index))
                    {
                        self.popup = Some(Popup::StrichlisteTransaction {
                            transaction: transaction.clone(),
                            scroll: 0,
                        });
                    }
                }
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Up => {
                self.strichliste.focus =
                    (self.strichliste.focus + ACTIONS.len() - 1) % ACTIONS.len()
            }
            KeyCode::Down => self.strichliste.focus = (self.strichliste.focus + 1) % ACTIONS.len(),
            KeyCode::Home => self.strichliste.focus = 0,
            KeyCode::End => self.strichliste.focus = ACTIONS.len() - 1,
            KeyCode::Char('p') => {
                self.strichliste.full_precision = !self.strichliste.full_precision
            }
            KeyCode::Enter => {
                if self.strichliste.focus == 3 {
                    self.strichliste.show_transactions = true;
                    return;
                }
                let kind = match self.strichliste.focus {
                    0 => Kind::Pay,
                    1 => Kind::Add,
                    _ => Kind::Send,
                };
                // A new action starts clean, without the previous outcome.
                self.strichliste.error = None;
                self.strichliste.message.clear();
                self.strichliste.form = Some(Form::new(kind, self.options.dry_run));
                if kind == Kind::Send && !self.options.dry_run {
                    self.send_strichliste(Command::LoadRecipients);
                }
            }
            _ => {}
        }
    }

    pub(super) fn handle_strichliste_input(&mut self, key: KeyEvent) {
        let Some(mut form) = self.strichliste.form.take() else {
            return;
        };
        if key.code == KeyCode::Esc {
            self.strichliste.message = "Form cancelled".into();
            return;
        }
        match form.step {
            Step::Loading => {
                form.input.handle_event(&InputEvent::Key(key));
            }
            Step::Recipients => {
                let count = form.recipients.len();
                let selected = form.selection.selected().unwrap_or(0);
                let index = match key.code {
                    KeyCode::Up => selected.saturating_sub(1),
                    KeyCode::Down => (selected + 1).min(count.saturating_sub(1)),
                    KeyCode::PageUp => selected.saturating_sub(10),
                    KeyCode::PageDown => (selected + 10).min(count.saturating_sub(1)),
                    KeyCode::Home => 0,
                    KeyCode::End => count.saturating_sub(1),
                    _ => selected,
                };
                form.selection.select((count > 0).then_some(index));
                match key.code {
                    KeyCode::Char('/') => {
                        form.input = Input::default();
                        form.filter_recipients();
                    }
                    KeyCode::Enter if count > 0 => {
                        form.recipient = form.recipients.get(index).cloned();
                        form.step = Step::Amount;
                        form.input = Input::default();
                    }
                    _ => {
                        let before = form.input.value().to_owned();
                        form.input.handle_event(&InputEvent::Key(key));
                        if form.input.value() != before {
                            form.filter_recipients();
                        }
                    }
                }
            }
            _ if key.code == KeyCode::Enter => match form.step {
                Step::Search if self.options.dry_run => {
                    let name = form.input.value().trim().to_owned();
                    if name.is_empty() {
                        self.strichliste.error = Some("enter a recipient name".into());
                    } else {
                        form.preview_recipient = Some(name);
                        form.input = Input::default();
                        form.step = Step::Amount;
                        self.strichliste.error = None;
                    }
                }
                Step::Search => {
                    form.step = Step::Loading;
                    self.strichliste.form = Some(form);
                    self.send_strichliste(Command::LoadRecipients);
                    return;
                }
                Step::Amount => match parse_amount(form.input.value()) {
                    Ok(amount) => {
                        form.amount = Some(amount);
                        form.input = Input::default();
                        form.step = Step::Comment;
                        self.strichliste.error = None;
                    }
                    Err(error) => self.strichliste.error = Some(error),
                },
                Step::Comment => {
                    // The form stays until the booking succeeded, so a
                    // cancelled confirmation or a server error loses nothing.
                    let command = form.command();
                    self.strichliste.form = Some(form);
                    // Enter on a form whose booking is already on its way
                    // must not book a second time.
                    if self.strichliste.booking_pending() {
                        self.set_status(
                            "This booking is already being submitted",
                            StatusKind::Info,
                        );
                        return;
                    }
                    match command {
                        Some(command) if self.safe_mode => {
                            self.popup = Some(Popup::ConfirmCommand {
                                pending: PendingCommand::Strichliste(command),
                                selected: ConfirmChoice::Cancel,
                            });
                        }
                        Some(command) => self.send_strichliste(command),
                        None => {}
                    }
                    return;
                }
                _ => {}
            },
            _ => {
                form.input.handle_event(&InputEvent::Key(key));
            }
        }
        self.strichliste.form = Some(form);
    }

    pub(super) fn send_strichliste(&mut self, command: Command) {
        self.dispatch_strichliste(command, true);
    }

    /// Polls (`announced == false`) stay out of the traffic pane and the
    /// status bar unless they fail, and are skipped while busy.
    fn dispatch_strichliste(&mut self, command: Command, announced: bool) {
        if self.strichliste.busy && !announced {
            return;
        }
        if self.strichliste.busy {
            // The read in flight already answers the same read.
            if self
                .strichliste
                .in_flight
                .as_ref()
                .is_some_and(|in_flight| in_flight.same_read(&command))
            {
                self.strichliste.announced = true;
                self.set_status("Strichliste is already reading that", StatusKind::Info);
                return;
            }
            // The latest command wins, except that nothing displaces a
            // booking the user already submitted.
            if self
                .strichliste
                .queued
                .as_ref()
                .is_some_and(Command::is_booking)
            {
                if let Some(form) = &mut self.strichliste.form {
                    if form.step == Step::Loading {
                        form.step = Step::Search;
                    }
                }
                self.set_status(
                    "Strichliste is busy — the queued booking is sent first",
                    StatusKind::Info,
                );
            } else {
                self.strichliste.queued = Some(command);
                self.announce_queued("Strichliste");
            }
            return;
        }
        let command =
            if matches!(command, Command::Refresh) && self.strichliste.transaction_offset > 0 {
                Command::RefreshAt(self.strichliste.transaction_offset)
            } else {
                command
            };
        if command.is_refresh() {
            self.strichliste.last_refresh = Some(Instant::now());
        }
        let error = command.validate().err().map(|error| error.to_string());
        let message = command.preview_lines().join(" | ");
        let error = error.or_else(|| {
            (!self
                .strichliste
                .tx
                .as_ref()
                .is_some_and(|tx| tx.send(command.clone()).is_ok()))
            .then(|| "Strichliste worker is not running".to_owned())
        });
        if let Some(error) = error {
            self.strichliste.error = Some(error.clone());
            if let Some(form) = &mut self.strichliste.form {
                if form.step == Step::Loading {
                    form.step = Step::Search;
                }
            }
            self.set_status(error, StatusKind::Error);
            return;
        }
        if !self.options.dry_run && command.is_booking() {
            self.strichliste.balance_stale = true;
            self.strichliste.rank_stale = true;
            self.strichliste.transactions_stale = true;
        }
        self.strichliste.busy = true;
        self.strichliste.in_flight = Some(command);
        self.strichliste.announced = announced;
        self.strichliste.error = None;
        self.strichliste.message = message.clone();
        if announced {
            self.traffic.push(traffic(
                if self.options.dry_run {
                    TrafficDirection::Dry
                } else {
                    TrafficDirection::Tx
                },
                message,
            ));
        }
    }

    pub(super) fn handle_strichliste_event(&mut self, event: Event) {
        self.strichliste.busy = false;
        self.strichliste.in_flight = None;
        if event.command.is_refresh() {
            self.strichliste.last_refresh = Some(Instant::now());
        }
        self.strichliste.error = None;
        let mut refresh = false;
        let message = match event.result {
            Ok(Response::Account {
                balance,
                rank,
                transactions,
            }) => {
                let mut errors = Vec::new();
                self.strichliste.balance_stale = balance.is_err();
                self.strichliste.rank_stale = rank.is_err();
                self.strichliste.transactions_stale = transactions.is_err();
                match transactions {
                    Ok(page) => self.set_transaction_page(page),
                    Err(error) => errors.push(error),
                }
                match balance {
                    Ok(value) => self.strichliste.balance = Some(value),
                    Err(error) => errors.push(error),
                }
                match rank {
                    Ok(value) => self.strichliste.rank = Some(value),
                    Err(error) => errors.push(error),
                }
                if errors.is_empty() {
                    "Account refreshed".into()
                } else {
                    self.strichliste.error = Some(errors.join("; "));
                    "Refresh incomplete; previous values retained".into()
                }
            }
            Ok(Response::Transactions(page)) => {
                self.set_transaction_page(page);
                "Transactions loaded".into()
            }
            Ok(Response::Recipients(users)) => {
                if let Some(form) = &mut self.strichliste.form {
                    if form.step == Step::Loading {
                        form.step = Step::Recipients;
                        form.all_recipients = users;
                        form.filter_recipients();
                    }
                }
                "Type to filter recipients; Up/Down select, Enter continues".into()
            }
            Ok(Response::Submitted) => {
                refresh = true;
                self.strichliste.form = None;
                "Transaction submitted".into()
            }
            Ok(Response::DryRun) => {
                if event.command.is_booking() {
                    self.strichliste.form = None;
                }
                if let Some(form) = &mut self.strichliste.form {
                    if form.step == Step::Loading {
                        form.step = Step::Search;
                    }
                }
                format!("dry-run: {}", event.command.preview_lines().join(" | "))
            }
            Err(error) => {
                if event.command.is_booking() && self.popup.is_none() {
                    self.popup = Some(Popup::StrichlisteError {
                        message: error.clone(),
                    });
                }
                if event.command.is_refresh() {
                    self.strichliste.balance_stale = true;
                    self.strichliste.rank_stale = true;
                    self.strichliste.transactions_stale = true;
                }
                if matches!(event.command, Command::Transactions(_)) {
                    self.strichliste.transactions_stale = true;
                }
                if let Some(form) = &mut self.strichliste.form {
                    if form.step == Step::Loading {
                        form.step = Step::Search;
                    }
                }
                self.strichliste.error = Some(error.clone());
                error
            }
        };
        self.strichliste.message = message.clone();
        let failed = self.strichliste.error.is_some();
        if self.strichliste.announced || failed {
            self.traffic.push(traffic(
                if failed {
                    TrafficDirection::Error
                } else {
                    TrafficDirection::Rx
                },
                message.clone(),
            ));
            self.set_status(
                message,
                if failed {
                    StatusKind::Error
                } else {
                    StatusKind::Info
                },
            );
        }
        if refresh {
            self.strichliste.transaction_offset = 0;
            self.strichliste.transaction_previous.clear();
            self.send_strichliste(Command::Refresh);
        }
        // After a booking the follow-up read goes first; the queued command
        // is sent when that read returns.
        if !self.strichliste.busy {
            if let Some(command) = self.strichliste.queued.take() {
                self.send_strichliste(command);
            }
        }
    }

    fn set_transaction_page(&mut self, page: TransactionPage) {
        let state = &mut self.strichliste;
        let previous_id = (page.offset == state.transaction_offset)
            .then(|| {
                state
                    .transaction_selection
                    .selected()
                    .and_then(|index| state.transactions.as_ref()?.get(index))
                    .map(|transaction| transaction.id)
            })
            .flatten();
        if page.offset > state.transaction_offset {
            state.transaction_previous.push(state.transaction_offset);
        } else if page.offset < state.transaction_offset {
            state
                .transaction_previous
                .retain(|offset| *offset < page.offset);
        }
        let selected = previous_id
            .and_then(|id| {
                page.entries
                    .iter()
                    .position(|transaction| transaction.id == id)
            })
            .or_else(|| {
                (!page.entries.is_empty()
                    || page.next_offset.is_some()
                    || !state.transaction_previous.is_empty())
                .then_some(0)
            });
        if page.offset != state.transaction_offset {
            state.transaction_selection = ListState::default();
        }
        state.transaction_selection.select(selected);
        state.transaction_offset = page.offset;
        state.transaction_total = page.total;
        state.transaction_next = page.next_offset;
        state.transactions_stale = false;
        state.transactions = Some(page.entries);
    }

    #[cfg(feature = "tui-mouse")]
    pub(super) fn handle_strichliste_click(
        &mut self,
        mouse: crossterm::event::MouseEvent,
        double_click: bool,
    ) {
        // Whichever list was drawn: transactions, recipients or actions.
        let Some(index) = self
            .hits
            .row(super::hits::Hit::StrichlisteList, mouse.column, mouse.row)
        else {
            return;
        };
        if self.strichliste.show_transactions {
            let count = self.strichliste.transactions.as_ref().map_or(0, Vec::len)
                + usize::from(self.strichliste.transaction_next.is_some())
                + usize::from(!self.strichliste.transaction_previous.is_empty());
            if index < count {
                self.strichliste.transaction_selection.select(Some(index));
                if double_click {
                    self.handle_strichliste_key(KeyEvent::from(KeyCode::Enter));
                }
            }
            return;
        }
        if let Some(form) = &mut self.strichliste.form {
            if form.step != Step::Recipients || index >= form.recipients.len() {
                return;
            }
            form.selection.select(Some(index));
            if double_click {
                self.handle_strichliste_input(KeyEvent::from(KeyCode::Enter));
            }
        } else if index < ACTIONS.len() {
            self.strichliste.focus = index;
            if double_click {
                self.handle_strichliste_key(KeyEvent::from(KeyCode::Enter));
            }
        }
    }
}

fn traffic(direction: TrafficDirection, payload: String) -> TrafficEntry {
    TrafficEntry {
        at: now_hms(),
        direction,
        transport: "http",
        target: "Strichliste".into(),
        payload,
        note: None,
        sections: Section::Overview.bit() | Section::Strichliste.bit(),
    }
}

#[cfg(test)]
mod tests;
