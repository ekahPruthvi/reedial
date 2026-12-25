#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use calamine::{Data, Reader, open_workbook_auto};
use chrono::{DateTime, Local, NaiveDate, NaiveTime, TimeDelta};
use rust_xlsxwriter::Workbook;
use tray_icon::menu::{IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

/// App identifier. Used as the Linux tray id and the Windows autostart value name.
const APP_ID: &str = "org.scu.reedial";
/// Stable GUID for the Windows tray icon (the Windows equivalent of APP_ID).
#[cfg_attr(not(windows), allow(dead_code))]
const APP_GUID: u128 = 0x9b2f6c14_a7e3_4d8a_9c51_e2b7d4f08a63;
/// GitHub repository that publishes releases for "Check for updates".
const UPDATE_OWNER: &str = "ekahPruthvi";
const UPDATE_REPO: &str = "reedial";

/// Folder in Documents that holds the India lead list, the CDR files and the masterlist.
const REDIAL_DOC_DIR: &str = "redial-doc";
/// Output workbook saved in the data folder.
const MASTERLIST_NAME: &str = "masterlist.xlsx";
/// File name prefixes (without the date and ".xlsx") in the data folder.
const INDIA_LIST_PREFIX: &str = "India Team lead list";
const CDR_PREFIX: &str = "CDR";
/// Redial rules text file in the data folder.
const REDIAL_LOGIC_NAME: &str = "redial logic.txt";
/// Prefix of today's call list file (without the date and ".xlsx").
const CALL_TODAY_PREFIX: &str = "callstoday";
/// Extra columns added at the end of masterlist.xlsx.
const STATUS_NAME_HEADER: &str = "status name";
const STATUS_FIRST_DATE_HEADER: &str = "status first date";

const RUN_HOUR: u32 = 19;
const RUN_MINUTE: u32 = 0;
/// Longest single sleep. The scheduler re-checks the wall clock after this, so
/// suspend/resume and timezone changes do not shift the 19:00 run.
const MAX_WAIT: Duration = Duration::from_secs(60 * 60);

const MSG_SUSPENDED: &str = "reedial is suspended and is saving ur resource";
const MSG_FAILED: &str = "redial list failed (click to know more)";
const MSG_READY: &str = "redial list is ready for today (Documents dir)";

const MENU_RUN_NOW: &str = "run-now";
const MENU_UPDATE: &str = "update";
const MENU_QUIT: &str = "quit";

#[derive(Clone)]
enum Status {
    Suspended,
    Ready(PathBuf),
    Failed(String),
}

impl Status {
    fn message(&self) -> &'static str {
        match self {
            Status::Suspended => MSG_SUSPENDED,
            Status::Ready(_) => MSG_READY,
            Status::Failed(_) => MSG_FAILED,
        }
    }

    fn detail(&self) -> String {
        match self {
            Status::Suspended => format!("next run: {RUN_HOUR:02}:{RUN_MINUTE:02} every day"),
            Status::Ready(path) => format!("saved: {}", path.display()),
            Status::Failed(err) => format!("error: {err}"),
        }
    }
}

enum Msg {
    Status(Status),
    UpdateDetail(String),
    Quit,
}

struct TrayUi {
    tray: TrayIcon,
    status_item: MenuItem,
    detail_item: MenuItem,
    status: Status,
}

impl TrayUi {
    fn show(&self) {
        let msg = self.status.message();
        self.status_item.set_text(msg);
        self.detail_item.set_text(self.status.detail());
        let _ = self.tray.set_tooltip(Some(msg));
    }

    fn set_status(&mut self, status: Status) {
        self.status = status;
        self.show();
    }

    fn set_update_detail(&self, text: String) {
        self.detail_item.set_text(text);
    }
}

fn main() {
    #[cfg(windows)]
    windows_platform::setup();

    let (tx, rx) = mpsc::channel::<Msg>();

    let status_item = MenuItem::with_id("status", MSG_SUSPENDED, false, None);
    let detail_item = MenuItem::with_id("detail", "", false, None);
    let run_item = MenuItem::with_id(MENU_RUN_NOW, "Generate redial list now", true, None);
    let update_item = MenuItem::with_id(MENU_UPDATE, "Check for updates", true, None);
    let quit_item = MenuItem::with_id(MENU_QUIT, "Quit", true, None);
    let separator = PredefinedMenuItem::separator();

    let menu = Menu::new();
    let items: [&dyn IsMenuItem; 6] = [
        &status_item,
        &detail_item,
        &separator,
        &run_item,
        &update_item,
        &quit_item,
    ];
    if let Err(e) = menu.append_items(&items) {
        eprintln!("reedial: cannot build tray menu: {e}");
        std::process::exit(1);
    }

    #[allow(unused_mut)]
    let mut builder = TrayIconBuilder::new()
        .with_id(APP_ID)
        .with_menu(Box::new(menu))
        .with_title("reedial")
        .with_tooltip(MSG_SUSPENDED)
        .with_icon(load_icon())
        .with_menu_on_left_click(true);
    #[cfg(windows)]
    {
        builder = builder.with_guid(APP_GUID);
    }

    let tray = match builder.build() {
        Ok(tray) => tray,
        Err(e) => {
            eprintln!("reedial: cannot create tray icon: {e}");
            std::process::exit(1);
        }
    };

    let mut ui = TrayUi {
        tray,
        status_item,
        detail_item,
        status: initial_status(),
    };
    ui.show();

    install_menu_handler(tx.clone());

    let tx_scheduler = tx.clone();
    if let Err(e) = thread::Builder::new()
        .name("scheduler".into())
        .spawn(move || scheduler(tx_scheduler))
    {
        eprintln!("reedial: cannot start scheduler: {e}");
        std::process::exit(1);
    }

    run_loop(&mut ui, &rx);
}

fn install_menu_handler(tx: Sender<Msg>) {
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        if event.id == MENU_RUN_NOW {
            let tx = tx.clone();
            thread::spawn(move || {
                let status = run_task_status(Local::now());
                let _ = tx.send(Msg::Status(status));
                wake();
            });
        } else if event.id == MENU_UPDATE {
            let tx = tx.clone();
            thread::spawn(move || {
                let _ = tx.send(Msg::UpdateDetail("checking for updates...".to_string()));
                wake();
                let detail = update_detail();
                let _ = tx.send(Msg::UpdateDetail(detail));
                wake();
            });
        } else if event.id == MENU_QUIT {
            let _ = tx.send(Msg::Quit);
            wake();
        }
    })));
}

fn handle_msg(ui: &mut TrayUi, msg: Msg) -> bool {
    match msg {
        Msg::Status(status) => {
            ui.set_status(status);
            true
        }
        Msg::UpdateDetail(text) => {
            ui.set_update_detail(text);
            true
        }
        Msg::Quit => false,
    }
}

#[cfg(not(windows))]
fn run_loop(ui: &mut TrayUi, rx: &Receiver<Msg>) {
    while let Ok(msg) = rx.recv() {
        if !handle_msg(ui, msg) {
            break;
        }
    }
}

#[cfg(windows)]
fn run_loop(ui: &mut TrayUi, rx: &Receiver<Msg>) {
    windows_platform::pump(|| {
        while let Ok(msg) = rx.try_recv() {
            if !handle_msg(ui, msg) {
                windows_platform::quit();
                break;
            }
        }
    });
}

#[cfg(windows)]
fn wake() {
    windows_platform::wake();
}

#[cfg(not(windows))]
fn wake() {}

/// Sleeps until the next 19:00 or midnight, then updates the status.
/// One long sleep, no polling.
fn scheduler(tx: Sender<Msg>) {
    loop {
        let now = Local::now();
        let run_at = next_run(now);
        let wake_at = run_at.min(next_midnight(now));

        loop {
            let now = Local::now();
            if now >= wake_at {
                break;
            }
            let wait = (wake_at - now).to_std().unwrap_or_default().min(MAX_WAIT);
            thread::sleep(wait);
        }

        let now = Local::now();
        if now >= run_at {
            let _ = tx.send(Msg::Status(run_task_status(now)));
        } else {
            // A new day started, so the list from yesterday is no longer "for today".
            let _ = tx.send(Msg::Status(Status::Suspended));
        }
        wake();
    }
}

fn next_run(now: DateTime<Local>) -> DateTime<Local> {
    let time = NaiveTime::from_hms_opt(RUN_HOUR, RUN_MINUTE, 0).expect("valid run time");
    let mut date = now.date_naive();
    let mut target = local_at(date, time);
    if target <= now {
        date = date.succ_opt().expect("valid date");
        target = local_at(date, time);
    }
    target
}

fn next_midnight(now: DateTime<Local>) -> DateTime<Local> {
    let date = now.date_naive().succ_opt().expect("valid date");
    local_at(date, NaiveTime::MIN)
}

fn local_at(date: NaiveDate, time: NaiveTime) -> DateTime<Local> {
    use chrono::{LocalResult, TimeZone};

    let naive = date.and_time(time);
    match Local.from_local_datetime(&naive) {
        LocalResult::Single(t) => t,
        LocalResult::Ambiguous(earliest, _) => earliest,
        LocalResult::None => {
            // This local time does not exist (DST gap). Use the time one hour later.
            let shifted = naive + TimeDelta::hours(1);
            Local
                .from_local_datetime(&shifted)
                .earliest()
                .unwrap_or_else(|| Local.from_utc_datetime(&shifted))
        }
    }
}

fn initial_status() -> Status {
    match task_path(Local::now().date_naive()) {
        Some(path) if path.is_file() => Status::Ready(path),
        _ => Status::Suspended,
    }
}

fn documents_dir() -> Option<PathBuf> {
    dirs::document_dir().or_else(|| dirs::home_dir().map(|home| home.join("Documents")))
}

fn data_dir() -> Option<PathBuf> {
    documents_dir().map(|dir| dir.join(REDIAL_DOC_DIR))
}

fn task_path(_date: NaiveDate) -> Option<PathBuf> {
    data_dir().map(|dir| dir.join(MASTERLIST_NAME))
}

fn run_task_status(now: DateTime<Local>) -> Status {
    match write_redial_list(now.date_naive()) {
        Ok(path) => Status::Ready(path),
        Err(err) => Status::Failed(err),
    }
}

fn write_redial_list(today: NaiveDate) -> Result<PathBuf, String> {
    let dir = data_dir().ok_or_else(|| "Documents directory not found".to_string())?;
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;

    let master_path = dir.join(MASTERLIST_NAME);
    let master_exists = master_path.is_file();
    let mut rows = if master_exists {
        let mut wb = open_workbook_auto(&master_path)
            .map_err(|e| format!("cannot read {}: {e}", master_path.display()))?;
        let sheet = wb
            .sheet_names()
            .first()
            .cloned()
            .ok_or_else(|| format!("{} has no sheets", master_path.display()))?;
        let range = wb
            .worksheet_range(&sheet)
            .map_err(|e| format!("cannot read {}: {e}", master_path.display()))?;
        range_to_rows(&range)
    } else {
        Vec::new()
    };

    let india_rows = read_india_sheet(&dir, today)?;
    if !master_exists {
        rows = india_rows.clone();
    }

    if rows.is_empty() || rows[0].is_empty() {
        return Err("masterlist has no header row".to_string());
    }

    let width = rows.iter().map(|row| row.len()).max().unwrap_or(0);
    for row in rows.iter_mut() {
        row.resize(width, String::new());
    }
    let status_col = ensure_header_col(&mut rows, STATUS_NAME_HEADER);
    let first_date_col = ensure_header_col(&mut rows, STATUS_FIRST_DATE_HEADER);
    let number_col = find_number_col(&rows[0])
        .ok_or_else(|| "number column not found in masterlist".to_string())?;

    if master_exists {
        append_india_rows(&mut rows, &india_rows, number_col);
    }

    write_xlsx(&master_path, &rows)?;

    let yesterday = today.pred_opt().ok_or_else(|| "invalid date".to_string())?;
    let cdr_path = find_dated_file(&dir, CDR_PREFIX, yesterday).ok_or_else(|| {
        format!(
            "CDR file for {} not found in {}",
            yesterday.format("%d-%m-%Y"),
            dir.display()
        )
    })?;
    let cdr = read_cdr(&cdr_path)?;

    let mut changed = false;
    for row in rows.iter_mut().skip(1) {
        if !row[status_col].trim().is_empty() || !row[first_date_col].trim().is_empty() {
            continue;
        }
        let key = norm_phone(&row[number_col]);
        if key.is_empty() {
            continue;
        }
        if let Some(entry) = cdr.get(&key) {
            row[status_col] = entry.status_name.clone();
            row[first_date_col] = entry.date.clone();
            changed = true;
        }
    }

    if changed {
        write_xlsx(&master_path, &rows)?;
    }

    write_call_today(&dir, &rows, today, number_col, status_col, first_date_col)?;
    Ok(master_path)
}

/// One rule group in redial logic.txt, keyed by the status name in the heading.
#[derive(Default)]
struct Cadence {
    /// Explicit days with a call action (Day N).
    days: HashSet<i64>,
    /// Repeating rules: every `step` days starting after `after`, up to `until`.
    periodic: Vec<Periodic>,
    /// When set, days 1..=cycle_len repeat as a loop.
    cycle_len: Option<i64>,
    /// No calls after this day number.
    max_day: Option<i64>,
    /// No calls after this many scheduled attempts (counted from day 1).
    max_attempts: Option<i64>,
    /// "Discontinue Calling" rules never produce a call.
    stop: bool,
}

struct Periodic {
    after: i64,
    step: i64,
    until: Option<i64>,
}

impl Cadence {
    /// True when the day rules alone schedule a call on this day number.
    fn scheduled(&self, day: i64) -> bool {
        if day < 1 {
            return false;
        }
        if let Some(len) = self.cycle_len {
            if len <= 0 {
                return false;
            }
            let effective = (day - 1).rem_euclid(len) + 1;
            return self.days.contains(&effective);
        }
        if self.days.contains(&day) {
            return true;
        }
        self.periodic.iter().any(|p| {
            day > p.after
                && p.step > 0
                && (day - p.after) % p.step == 0
                && p.until.is_none_or(|u| day <= u)
        })
    }

    /// Number of scheduled call attempts from day 1 through `day`.
    fn attempts_through(&self, day: i64) -> i64 {
        let mut count = 0;
        for d in 1..=day {
            if self.scheduled(d) {
                count += 1;
            }
        }
        count
    }

    /// Returns true when the cadence schedules a call on this day number.
    fn calls_on(&self, day: i64) -> bool {
        if self.stop || day < 1 {
            return false;
        }
        if let Some(max) = self.max_day {
            if day > max {
                return false;
            }
        }
        if !self.scheduled(day) {
            return false;
        }
        if let Some(max) = self.max_attempts {
            if self.attempts_through(day) > max {
                return false;
            }
        }
        true
    }
}

/// Parses the rules of redial logic.txt into one cadence per status heading.
fn parse_redial_logic(text: &str) -> HashMap<String, Cadence> {
    let text = text.trim_start_matches('\u{feff}');
    let mut map = HashMap::new();
    let mut current: Option<String> = None;
    let mut cadence = Cadence::default();

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("//") {
            if let Some(name) = current.take() {
                map.insert(name, std::mem::take(&mut cadence));
            }
            let title = line
                .trim_start_matches('/')
                .trim_end_matches('/')
                .trim_end_matches('-')
                .trim();
            current = Some(norm_header(title));
            cadence = Cadence::default();
            continue;
        }
        if current.is_some() {
            apply_rule(&mut cadence, line);
        }
    }
    if let Some(name) = current.take() {
        map.insert(name, cadence);
    }
    map
}

fn apply_rule(cadence: &mut Cadence, line: &str) {
    let lower = line.to_lowercase();
    let l = lower.trim();
    if l.contains("discontinue") {
        cadence.stop = true;
        return;
    }
    if l.starts_with("every") {
        // Every <step> days after Day <after> - <action> [(For <until> Days)]
        let action = l.split_once('-').map(|(_, a)| a).unwrap_or("");
        if !is_call_action(action) {
            return;
        }
        let nums = numbers_in(l);
        let step = nums.first().copied().unwrap_or(0);
        let after = nums.get(1).copied().unwrap_or(0);
        let until = if l.contains("for ") && l.contains("days)") {
            nums.get(2).copied()
        } else {
            None
        };
        cadence.periodic.push(Periodic { after, step, until });
        return;
    }
    if l.starts_with("repeat") {
        // Repeat Days 1 through 6 for 2nd cycle
        if let Some((_, after_through)) = l.split_once("through") {
            if let Some(len) = numbers_in(after_through).first().copied() {
                cadence.cycle_len = Some(len);
            }
        }
        return;
    }
    if l.starts_with("no calling") {
        // No calling after 8 attempts or 120 days.
        if let Some((_, after_or)) = l.split_once(" or ") {
            if let Some(max) = numbers_in(after_or).first().copied() {
                cadence.max_day = Some(max);
            }
        }
        if l.contains("attempt") {
            let before_or = l.split(" or ").next().unwrap_or(l);
            if let Some(max) = numbers_in(before_or).first().copied() {
                cadence.max_attempts = Some(max);
            }
        }
        return;
    }
    if l.starts_with("after ") && l.contains("attempt") {
        // After 20 attempts disposition as DC - Disconnected
        if let Some(max) = numbers_in(l).first().copied() {
            cadence.max_attempts = Some(max);
        }
        return;
    }
    if l.starts_with("day") {
        // Day <n>: <action>
        let Some((head, action)) = l.split_once(':') else {
            return;
        };
        let Some(day) = numbers_in(head).first().copied() else {
            return;
        };
        if is_call_action(action) {
            cadence.days.insert(day);
        }
    }
}

/// True when a rule action schedules a call.
fn is_call_action(action: &str) -> bool {
    let a = action.to_lowercase();
    if a.contains("discontinue") || a.contains("transfer") {
        return false;
    }
    a.contains("call") || a.contains("final attempt")
}

/// Returns all digit runs in the text as numbers, in order.
fn numbers_in(text: &str) -> Vec<i64> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            cur.push(ch);
        } else if !cur.is_empty() {
            if let Ok(n) = cur.parse() {
                out.push(n);
            }
            cur.clear();
        }
    }
    if !cur.is_empty() {
        if let Ok(n) = cur.parse() {
            out.push(n);
        }
    }
    out
}

/// Writes callstoday-<date>.xlsx with the rows that need a call today.
/// Columns are copied from the masterlist up to and including "Sale Date".
fn write_call_today(
    dir: &Path,
    rows: &[Vec<String>],
    today: NaiveDate,
    number_col: usize,
    status_col: usize,
    first_date_col: usize,
) -> Result<(), String> {
    let logic_path = dir.join(REDIAL_LOGIC_NAME);
    let text = fs::read_to_string(&logic_path)
        .map_err(|e| format!("cannot read {}: {e}", logic_path.display()))?;
    let cadences = parse_redial_logic(&text);

    let sale_col = rows[0]
        .iter()
        .position(|h| norm_header(h) == "sale date")
        .ok_or_else(|| "Sale Date column not found in masterlist".to_string())?;
    let keep = sale_col + 1;

    let mut out: Vec<Vec<String>> = Vec::new();
    out.push(rows[0][..keep].to_vec());

    for row in rows.iter().skip(1) {
        let status = row.get(status_col).map(String::as_str).unwrap_or("").trim();
        let first_date = row.get(first_date_col).map(String::as_str).unwrap_or("").trim();
        if status.is_empty() || first_date.is_empty() {
            continue;
        }
        if norm_phone(row.get(number_col).map(String::as_str).unwrap_or("")).is_empty() {
            continue;
        }
        let Some(day0) = parse_flexible_date(first_date) else {
            continue;
        };
        let Some(cadence) = cadences.get(&norm_header(status)) else {
            continue;
        };
        let day = (today - day0).num_days();
        if cadence.calls_on(day) {
            out.push(row[..keep].to_vec());
        }
    }

    let path = dir.join(format!(
        "{}-{}.xlsx",
        CALL_TODAY_PREFIX,
        today.format("%d-%m-%Y")
    ));
    write_xlsx(&path, &out)
}

/// Reads today's India Team lead list file and its today's-date sheet.
fn read_india_sheet(dir: &Path, today: NaiveDate) -> Result<Vec<Vec<String>>, String> {
    let india_path = find_dated_file(dir, INDIA_LIST_PREFIX, today).ok_or_else(|| {
        format!(
            "India Team lead list for {} not found in {}",
            today.format("%d-%m-%Y"),
            dir.display()
        )
    })?;
    let mut wb = open_workbook_auto(&india_path)
        .map_err(|e| format!("cannot read {}: {e}", india_path.display()))?;
    let sheet = wb
        .sheet_names()
        .into_iter()
        .find(|name| date_in_text(name, today))
        .ok_or_else(|| {
            format!(
                "sheet for {} not found in {}",
                today.format("%d-%m-%Y"),
                india_path.display()
            )
        })?;
    let range = wb
        .worksheet_range(&sheet)
        .map_err(|e| format!("cannot read {}: {e}", india_path.display()))?;
    Ok(range_to_rows(&range))
}

/// Appends data rows from today's India list to masterlist rows.
/// India columns are matched to masterlist columns by header name.
/// Rows whose phone number is already in masterlist are skipped.
fn append_india_rows(rows: &mut Vec<Vec<String>>, india: &[Vec<String>], number_col: usize) {
    if india.len() < 2 || rows.is_empty() {
        return;
    }
    let width = rows[0].len();
    let header_map: HashMap<String, usize> = rows[0]
        .iter()
        .enumerate()
        .map(|(i, h)| (norm_header(h), i))
        .collect();
    let india_headers: Vec<String> = india[0].iter().map(|h| norm_header(h)).collect();
    let india_number_col = find_number_col(&india[0]).unwrap_or(number_col);

    let mut seen: HashSet<String> = rows
        .iter()
        .skip(1)
        .map(|row| norm_phone(row.get(number_col).map(String::as_str).unwrap_or("")))
        .filter(|key| !key.is_empty())
        .collect();

    for irow in india.iter().skip(1) {
        let mut new_row = vec![String::new(); width];
        for (ic, value) in irow.iter().enumerate() {
            let Some(header) = india_headers.get(ic) else {
                continue;
            };
            if let Some(&mc) = header_map.get(header) {
                new_row[mc] = value.clone();
            }
        }
        if new_row.iter().all(|v| v.trim().is_empty()) {
            continue;
        }
        let key = norm_phone(irow.get(india_number_col).map(String::as_str).unwrap_or(""));
        if !key.is_empty() && !seen.insert(key) {
            continue;
        }
        rows.push(new_row);
    }
}

struct CdrEntry {
    status_name: String,
    date: String,
    sort_date: Option<NaiveDate>,
}

/// Reads the first sheet of the CDR file and indexes it by phone number.
/// When a number appears more than once, the earliest Call Start Time wins.
fn read_cdr(path: &Path) -> Result<HashMap<String, CdrEntry>, String> {
    let mut wb =
        open_workbook_auto(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let sheet = wb
        .sheet_names()
        .first()
        .cloned()
        .ok_or_else(|| format!("{} has no sheets", path.display()))?;
    let range = wb
        .worksheet_range(&sheet)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let rows = range_to_rows(&range);
    if rows.is_empty() {
        return Err(format!("{} is empty", path.display()));
    }
    let headers = &rows[0];
    let phone_col = find_phone_col(headers)
        .ok_or_else(|| format!("Phone Number column not found in {}", path.display()))?;
    let status_col = {
        let norm: Vec<String> = headers.iter().map(|h| norm_header(h)).collect();
        norm.iter()
            .position(|h| h == "status name")
            .or_else(|| norm.iter().position(|h| h == "status"))
            .ok_or_else(|| format!("status name column not found in {}", path.display()))?
    };
    let time_col = {
        let norm: Vec<String> = headers.iter().map(|h| norm_header(h)).collect();
        norm.iter()
            .position(|h| h == "call start time" || h.contains("call start"))
            .ok_or_else(|| format!("Call Start Time column not found in {}", path.display()))?
    };

    let mut map: HashMap<String, CdrEntry> = HashMap::new();
    for row in rows.iter().skip(1) {
        let key = norm_phone(row.get(phone_col).map(String::as_str).unwrap_or(""));
        if key.is_empty() {
            continue;
        }
        let status_name = row.get(status_col).cloned().unwrap_or_default();
        let date = row.get(time_col).map(|s| date_part(s)).unwrap_or_default();
        let sort_date = parse_flexible_date(&date);
        let replace = match map.get(&key) {
            None => true,
            Some(old) => match (sort_date, old.sort_date) {
                (Some(new), Some(old_date)) => new < old_date,
                _ => false,
            },
        };
        if replace {
            map.insert(
                key,
                CdrEntry {
                    status_name,
                    date,
                    sort_date,
                },
            );
        }
    }
    Ok(map)
}

fn range_to_rows(range: &calamine::Range<Data>) -> Vec<Vec<String>> {
    range
        .rows()
        .map(|row| row.iter().map(cell_text).collect())
        .collect()
}

fn cell_text(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(s) => s.clone(),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => {
            if f.fract() == 0.0 && f.abs() < 1e15 {
                format!("{}", *f as i64)
            } else {
                f.to_string()
            }
        }
        Data::Bool(b) => b.to_string(),
        Data::DateTime(dt) => {
            let (y, m, d, _, _, _, _) = dt.to_ymd_hms_milli();
            format!("{m}/{d}/{y}")
        }
        Data::DateTimeIso(s) => s.clone(),
        Data::DurationIso(s) => s.clone(),
        Data::Error(e) => format!("{e}"),
    }
}

fn date_part(text: &str) -> String {
    let text = text.trim();
    let first = text
        .split(|c: char| c.is_whitespace() || c == 'T')
        .next()
        .unwrap_or("");
    first.to_string()
}

fn parse_flexible_date(text: &str) -> Option<NaiveDate> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    for fmt in [
        "%m/%d/%Y", "%d/%m/%Y", "%Y-%m-%d", "%m/%d/%y", "%d-%m-%Y", "%d.%m.%Y",
    ] {
        if let Ok(d) = NaiveDate::parse_from_str(text, fmt) {
            return Some(d);
        }
    }
    None
}

/// Lowercases and keeps only words (runs of letters and digits).
fn norm_header(s: &str) -> String {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn find_number_col(headers: &[String]) -> Option<usize> {
    let norm: Vec<String> = headers.iter().map(|h| norm_header(h)).collect();
    const EXACT: &[&str] = &[
        "phone number",
        "number",
        "phone",
        "mobile number",
        "mobile",
        "contact number",
        "phone no",
        "phone number 1",
    ];
    for cand in EXACT {
        if let Some(i) = norm.iter().position(|h| h == cand) {
            return Some(i);
        }
    }
    norm.iter()
        .position(|h| h.contains("phone") || h.contains("number"))
}

fn find_phone_col(headers: &[String]) -> Option<usize> {
    let norm: Vec<String> = headers.iter().map(|h| norm_header(h)).collect();
    const EXACT: &[&str] = &[
        "phone number",
        "phone",
        "number",
        "mobile number",
        "mobile",
        "contact number",
        "phone no",
    ];
    for cand in EXACT {
        if let Some(i) = norm.iter().position(|h| h == cand) {
            return Some(i);
        }
    }
    norm.iter()
        .position(|h| h.contains("phone") || h.contains("number"))
}

fn norm_phone(s: &str) -> String {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        s.trim().to_string()
    } else {
        digits
    }
}

/// Finds the column with this header, or appends it at the end of the header row.
fn ensure_header_col(rows: &mut Vec<Vec<String>>, name: &str) -> usize {
    let want = norm_header(name);
    if let Some(i) = rows[0].iter().position(|h| norm_header(h) == want) {
        return i;
    }
    let col = rows[0].len();
    rows[0].push(name.to_string());
    for row in rows.iter_mut().skip(1) {
        row.resize(col + 1, String::new());
    }
    col
}

fn write_xlsx(path: &Path, rows: &[Vec<String>]) -> Result<(), String> {
    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    for (r, row) in rows.iter().enumerate() {
        for (c, value) in row.iter().enumerate() {
            if value.is_empty() {
                continue;
            }
            sheet
                .write_string(r as u32, c as u16, value)
                .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        }
    }
    workbook
        .save(path)
        .map_err(|e| format!("cannot save {}: {e}", path.display()))?;
    Ok(())
}

/// Finds a file in `dir` whose name starts with `prefix`, ends with `.xlsx`,
/// and contains the given date in a common date format.
fn find_dated_file(dir: &Path, prefix: &str, date: NaiveDate) -> Option<PathBuf> {
    let prefix = prefix.to_lowercase();
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_lowercase();
        if lower.starts_with("~$") || !lower.ends_with(".xlsx") || !lower.starts_with(&prefix) {
            continue;
        }
        if date_in_text(&lower, date) {
            return Some(path);
        }
    }
    None
}

fn date_in_text(text: &str, date: NaiveDate) -> bool {
    const FORMATS: &[&str] = &[
        "%d-%m-%Y",
        "%d-%m-%y",
        "%d/%m/%Y",
        "%d/%m/%y",
        "%d.%m.%Y",
        "%d.%m.%y",
        "%d_%m_%Y",
        "%d_%m_%y",
        "%-d-%-m-%Y",
        "%-d-%-m-%y",
        "%-d/%-m/%Y",
        "%-d/%-m/%y",
        "%-d.%-m.%Y",
        "%-d.%-m.%y",
        "%-d %-m %Y",
        "%d %m %Y",
        "%Y-%m-%d",
        "%Y_%m_%d",
        "%Y%m%d",
        "%d%m%Y",
        "%d%m%y",
        "%m-%d-%Y",
        "%m-%d-%y",
        "%m/%d/%Y",
        "%m/%d/%y",
        "%m.%d.%Y",
        "%m.%d.%y",
        "%-m-%-d-%Y",
        "%-m-%-d-%y",
        "%-m/%-d/%Y",
        "%-m/%-d/%y",
    ];
    let text = text.to_lowercase();
    FORMATS
        .iter()
        .any(|fmt| text.contains(&date.format(fmt).to_string().to_lowercase()))
}

/// Checks GitHub releases and installs a newer version.
/// Returns a short text for the tray. Restarts the app after a successful update.
fn update_detail() -> String {
    let result = self_update::backends::github::Update::configure()
        .repo_owner(UPDATE_OWNER)
        .repo_name(UPDATE_REPO)
        .bin_name("reedial")
        .target(self_update::get_target())
        .current_version(env!("CARGO_PKG_VERSION"))
        .show_output(false)
        .show_download_progress(false)
        .no_confirm(true)
        .build()
        .map_err(|e| e.to_string())
        .and_then(|updater| updater.update().map_err(|e| e.to_string()));

    match result {
        Ok(self_update::VersionStatus::UpToDate(version)) => format!("up to date (v{version})"),
        Ok(self_update::VersionStatus::Updated(version)) => match self_update::restart::restart() {
            Ok(never) => match never {},
            Err(e) => format!("updated to v{version}, restart failed: {e}"),
        },
        Ok(_) => "update finished".to_string(),
        Err(e) => format!("update failed: {e}"),
    }
}

#[cfg(windows)]
const ICON_BYTES: &[u8] = include_bytes!("../icons/reedial.ico");
#[cfg(not(windows))]
const ICON_BYTES: &[u8] = include_bytes!("../icons/reedial.png");

fn load_icon() -> Icon {
    let img = image::load_from_memory(ICON_BYTES)
        .expect("cannot decode the icon in icons/")
        .to_rgba8();
    let (width, height) = img.dimensions();
    Icon::from_rgba(img.into_raw(), width, height).expect("invalid icon in icons/")
}

#[cfg(windows)]
mod windows_platform {
    use super::APP_ID;
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegOpenKeyExW, RegSetValueExW,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentThreadId, IDLE_PRIORITY_CLASS, SetPriorityClass,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, MSG, PostThreadMessageW, TranslateMessage, WM_QUIT,
    };

    /// WM_APP: a private message that wakes the main loop.
    const WM_WAKE: u32 = 0x8000;

    static MAIN_THREAD_ID: AtomicU32 = AtomicU32::new(0);

    pub fn setup() {
        unsafe {
            // Idle priority: the process lets every other app go first.
            SetPriorityClass(GetCurrentProcess(), IDLE_PRIORITY_CLASS);
        }
        MAIN_THREAD_ID.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
        register_autostart();
    }

    pub fn wake() {
        let id = MAIN_THREAD_ID.load(Ordering::Relaxed);
        if id != 0 {
            unsafe {
                PostThreadMessageW(id, WM_WAKE, 0, 0);
            }
        }
    }

    pub fn quit() {
        let id = MAIN_THREAD_ID.load(Ordering::Relaxed);
        if id != 0 {
            unsafe {
                PostThreadMessageW(id, WM_QUIT, 0, 0);
            }
        }
    }

    /// Runs the Win32 message loop on the main thread. `on_wake` runs for each wake message.
    pub fn pump(mut on_wake: impl FnMut()) {
        let mut msg = MSG::default();
        loop {
            let result = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
            if result <= 0 {
                break;
            }
            if msg.hwnd.is_null() && msg.message == WM_WAKE {
                on_wake();
            } else {
                unsafe {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Adds the app to HKCU\...\Run so it starts at login. Runs on every launch in release builds.
    fn register_autostart() {
        if cfg!(debug_assertions) {
            return;
        }
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let value = format!("\"{}\"", exe.display());
        let subkey = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        let name = wide(APP_ID);
        let data = wide(&value);
        unsafe {
            let mut key: HKEY = std::ptr::null_mut();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut key,
            ) != ERROR_SUCCESS
            {
                return;
            }
            RegSetValueExW(
                key,
                name.as_ptr(),
                0,
                REG_SZ,
                data.as_ptr() as *const u8,
                (data.len() * 2) as u32,
            );
            RegCloseKey(key);
        }
    }
}
