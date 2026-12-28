//! What SpatiKey shows while the vault is shut: setting it up, the recovery code, pairing this
//! device with a Mac, setting Touch ID up again from the recovery code, and the locked screen
//! with its one button.

use spatiand_app::ui::{look, theme, Button, Field, Icon, Input, List, Painter, Rect, Row, Typed};
use spatiand_app::{Gl, Key};
use spatikey_core::wire::Found;
use zeroize::{Zeroize, Zeroizing};

use crate::ui::{self, View, Want};

// --- the service is not there ---

/// SpatiKey's service cannot be reached: Spatiand is not running on this computer.
pub struct Away {
    pub why: String,
    retry: Button,
}

impl Away {
    pub fn new(why: String) -> Away {
        Away { why, retry: ui::keyed_button() }
    }

    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, view: &View) {
        let mut all = ui::page(p);
        look::header(p, gl, &mut all, "SpatiKey", "");
        ui::foot(p, gl, &mut all, "[Enter] Try again", view);
        let mut column = ui::column(all, ui::COLUMN);
        column.take_top(20.0);
        ui::prose(
            p,
            gl,
            &mut column,
            "SpatiKey cannot reach its service on this computer. The service is part of Spatiand and runs while Spatiand does: start Spatiand, then try again.",
            theme::ink_row(),
        );
        if !self.why.is_empty() {
            ui::prose(p, gl, &mut column, &self.why, theme::ink_hint());
        }
        column.take_top(8.0);
        let row = column.take_top(Button::HEIGHT);
        self.retry.focused = true;
        let width = Button::icon_width(p, gl, "Try again");
        self.retry.draw_icon(p, gl, Rect { w: width, ..row }, Icon::Refresh, "Try again");
    }

    pub fn input(&mut self, input: &Input) -> Want {
        if self.retry.input(input) {
            return Want::Status;
        }
        Want::Nothing
    }
}

// --- setting up ---

/// A Mac with Touch ID and no vault: what SpatiKey is, and the button that makes the vault.
pub struct SetUp {
    go: Button,
}

impl SetUp {
    pub fn new() -> SetUp {
        SetUp { go: ui::keyed_button() }
    }

    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, view: &View) {
        let mut all = ui::page(p);
        let beside = if view.status.name.is_empty() { String::new() } else { format!("on {}", view.status.name) };
        look::header(p, gl, &mut all, "Set up SpatiKey", &beside);
        ui::foot(p, gl, &mut all, "[Enter] Set up SpatiKey", view);
        let side = 150.0;
        let mark = Rect::new(all.right() - side - 20.0, all.y + 30.0, side, side);
        ui::mark(p, gl, mark);
        let mut column = ui::column(all, (all.w - side - 90.0).min(ui::COLUMN));
        column.take_top(20.0);
        ui::prose(
            p,
            gl,
            &mut column,
            "SpatiKey keeps your passwords, passkeys and two-factor codes in one vault, encrypted, on every Spatiand you link.",
            theme::ink(),
        );
        let sensor = view.sensor();
        ui::prose(
            p,
            gl,
            &mut column,
            &format!("Only {sensor} on this device opens it, and the devices you add later with their own. Devices with no sensor of their own ask one of them each time, and only while they are on the same network as it, never over Tailscale."),
            theme::ink_row(),
        );
        ui::prose(
            p,
            gl,
            &mut column,
            &format!("Setting up makes the vault, asks for your finger, and shows a recovery code once: the way back in on the day {} cannot open it.", ui::sensor_named(&view.status.kind)),
            theme::ink_row(),
        );
        column.take_top(12.0);
        let row = column.take_top(Button::HEIGHT);
        match view.waiting {
            Some((since, words)) => ui::waiting(p, gl, row, since, words),
            None => {
                self.go.focused = true;
                let width = Button::icon_width(p, gl, "Set up SpatiKey");
                self.go.draw_icon(p, gl, Rect { w: width, ..row }, Icon::Lock, "Set up SpatiKey");
            }
        }
    }

    pub fn input(&mut self, input: &Input, view: &View) -> Want {
        if !view.busy() && self.go.input(input) {
            return Want::SetUp;
        }
        Want::Nothing
    }
}

// --- the recovery code, shown once ---

/// Where the window goes once a recovery code shown is said to be saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum After {
    /// Shown after setting up: to the screen that follows from how things stand.
    SetUp,
    /// A new code from settings, or a holder removed there: back to them.
    Settings,
    /// A code made here before and never seen through, shown on opening: to the list.
    List,
}

/// The recovery code, large, with what to do with it -- and then, before it goes for good, the
/// question whether that was done. There is no copy button: the room's clipboard is shared
/// with every computer it is linked to.
pub struct ShowCode {
    code: Zeroizing<String>,
    /// Where "Yes, it is saved" leads.
    pub after: After,
    /// Said over the code, before it: that it replaces the one before.
    note: Option<String>,
    asking: bool,
    saved: Button,
    sure: Button,
    again: Button,
    /// In the question: whether the keys are on "Show it again".
    on_again: bool,
}

impl ShowCode {
    pub fn new(code: Zeroizing<String>, after: After) -> ShowCode {
        ShowCode { code, after, note: None, asking: false, saved: ui::keyed_button(), sure: Button::default(), again: Button::default(), on_again: true }
    }

    /// The same, with what the code replaces said over it.
    pub fn noting(mut self, note: impl Into<String>) -> ShowCode {
        self.note = Some(note.into());
        self
    }

    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, view: &View) {
        let mut all = ui::page(p);
        if self.asking {
            look::header(p, gl, &mut all, "Saved?", "");
            ui::foot(p, gl, &mut all, "[\u{2190}] [\u{2192}] Choose  [Enter] Answer", view);
            let mut column = ui::column(all, ui::COLUMN);
            column.take_top(20.0);
            ui::prose(
                p,
                gl,
                &mut column,
                &format!("SpatiKey will not show this code again. Is it saved in {} as \u{201C}SpatiKey recovery\u{201D}?", ui::keeper()),
                theme::ink(),
            );
            column.take_top(12.0);
            let mut row = column.take_top(Button::HEIGHT);
            let sure_w = Button::width(p, gl, "Yes, it is saved");
            self.sure.focused = !self.on_again;
            self.sure.draw(p, gl, row.take_left(sure_w), "Yes, it is saved");
            row.take_left(14.0);
            let again_w = Button::width(p, gl, "Show it again");
            self.again.focused = self.on_again;
            self.again.draw(p, gl, row.take_left(again_w), "Show it again");
            return;
        }
        let title = if self.note.is_some() { "Your new recovery code" } else { "Your recovery code" };
        look::header(p, gl, &mut all, title, "shown this once");
        ui::foot(p, gl, &mut all, "[Enter] Saved it", view);
        let mut column = ui::column(all, ui::COLUMN.max(1110.0));
        column.take_top(12.0);
        if let Some(note) = &self.note {
            ui::prose(p, gl, &mut column, note, look::trouble());
        }
        ui::recovery_code(p, gl, &mut column, &self.code);
        ui::prose(
            p,
            gl,
            &mut column,
            ui::save_code_on(std::env::consts::OS),
            theme::ink(),
        );
        ui::prose(
            p,
            gl,
            &mut column,
            &format!("It is the only way back into the vault if the fingers enrolled in {} change. There is no copy button on purpose: Spatiand\u{2019}s clipboard is shared with the computers it is linked to.", ui::sensor_named(&view.status.kind)),
            theme::ink_row(),
        );
        column.take_top(8.0);
        let row = column.take_top(Button::HEIGHT);
        self.saved.focused = true;
        let width = Button::width(p, gl, "Saved it");
        self.saved.draw(p, gl, Rect { w: width, ..row }, "Saved it");
    }

    pub fn input(&mut self, input: &Input) -> Want {
        if !self.asking {
            if self.saved.input(input) {
                self.asking = true;
                // On the answer that changes nothing: the Enter that pressed "Saved it", held
                // or pressed once more, does not say yes as well.
                self.on_again = true;
            }
            return Want::Nothing;
        }
        if let Input::Key { key: Key::Left | Key::Right | Key::Tab | Key::Up | Key::Down, .. } = input {
            self.on_again = !self.on_again;
            return Want::Nothing;
        }
        if let Input::Key { key: Key::Escape, .. } = input {
            self.asking = false;
            return Want::Nothing;
        }
        self.sure.focused = !self.on_again;
        self.again.focused = self.on_again;
        if self.sure.input(input) {
            return Want::CodeSaved { after: self.after, code: self.code.clone() };
        }
        if self.again.input(input) {
            self.asking = false;
        }
        Want::Nothing
    }
}

// --- Touch ID set up again from the recovery code ---

/// The recovery code typed in, for Touch ID on this Mac to be given a key to the vault again:
/// after the fingers changed, on a Mac the vault has reached that never had one, or asked for in
/// settings.
pub struct Recover {
    field: Field,
    go: Button,
    back: Button,
    /// Opened from settings, where Back leads; otherwise there is nowhere else to go.
    pub from_settings: bool,
    /// Opened from the screen of a device not added yet, where Back leads.
    pub from_join: bool,
    /// The code asked for is another vault's, this its id: the one that has arrived from a linked
    /// device, to move to. Back leads to the choice between the two.
    moving: Option<String>,
    /// 0: the field; 1: the button.
    focus: usize,
    pointer: (f32, f32),
}

impl Recover {
    pub fn new(from_settings: bool) -> Recover {
        let mut field = Field::default();
        field.hint = "XXXXX-XXXXX-XXXXX-XXXXX-XXXXX".into();
        field.secret = true;
        field.focused = true;
        Recover { field, go: Button::default(), back: Button::default(), from_settings, from_join: false, moving: None, focus: 0, pointer: (0.0, 0.0) }
    }

    /// From the screen of a device the vault has reached and no holder has added yet.
    pub fn from_join() -> Recover {
        let mut page = Recover::new(false);
        page.from_join = true;
        page
    }

    /// For the vault `other`, which has arrived from a linked device and which this one moves to.
    pub fn moving(other: String) -> Recover {
        let mut page = Recover::new(false);
        page.moving = Some(other);
        page
    }

    fn can_go_back(&self, view: &View) -> bool {
        self.from_settings || self.from_join || self.moving.is_some() || view.fingers_changed
    }

    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, view: &View) {
        let mut all = ui::page(p);
        let (sensor, me) = (view.sensor(), view.me());
        let set_up = match (&self.moving, sensor) {
            (Some(_), _) => "Move to that vault",
            (None, "Touch ID") => "Set up Touch ID",
            (None, _) => "Set up the fingerprint",
        };
        // A device the vault reached, whose sensor never had a key to it, is told so.
        let new_here = !view.status.opens_here && !view.fingers_changed && !self.from_settings;
        let title = match &self.moving {
            Some(_) => "Move to the other vault".to_string(),
            None if new_here => format!("Open SpatiKey on {me}"),
            None => format!("{set_up} again"),
        };
        if self.can_go_back(view) {
            look::top(p, gl, &mut all, &mut self.back, "Back", Icon::Back, &title, "");
        } else {
            look::header(p, gl, &mut all, &title, "");
        }
        let hint = if self.can_go_back(view) { format!("[Enter] {set_up}  [Esc] Back") } else { format!("[Enter] {set_up}") };
        ui::foot(p, gl, &mut all, &hint, view);
        let mut column = ui::column(all, ui::COLUMN);
        column.take_top(10.0);
        let said = if self.moving.is_some() {
            let from = view.status.other_vault.as_ref().map_or_else(|| "a linked device".into(), ui::maker);
            format!(
                "Enter the recovery code of the vault from {from}, the one shown when it was set up there. {me} then opens that vault with {sensor}, and its own no more: what is only in its own stays where it is, unopened."
            )
        } else if new_here {
            format!("The vault has reached {me}, but {sensor} here has no key to it yet. Enter the recovery code you saved in {} as \u{201C}SpatiKey recovery\u{201D} to give it one.", ui::keeper())
        } else {
            format!("Enter the recovery code you saved in {} as \u{201C}SpatiKey recovery\u{201D}. SpatiKey then sets {sensor} up on {me} again, with the fingers enrolled now.", ui::keeper())
        };
        ui::prose(p, gl, &mut column, &said, theme::ink());
        column.take_top(6.0);
        let busy = view.busy();
        self.field.focused = self.focus == 0 && !busy;
        self.field.draw(p, gl, Rect { w: column.w.min(760.0), ..column.take_top(Field::HEIGHT) });
        column.take_top(18.0);
        let row = column.take_top(Button::HEIGHT);
        match view.waiting {
            Some((since, words)) => ui::waiting(p, gl, row, since, words),
            None => {
                self.go.focused = self.focus == 1;
                let width = Button::icon_width(p, gl, set_up);
                self.go.draw_icon(p, gl, Rect { w: width, ..row }, Icon::Lock, set_up);
            }
        }
    }

    fn submit(&mut self) -> Want {
        let typed = Zeroizing::new(self.field.text.trim().to_string());
        if typed.is_empty() {
            self.focus = 0;
            return Want::Nothing;
        }
        match &self.moving {
            Some(other) => Want::MoveVault { other: other.clone(), code: typed },
            None => Want::Recover(typed),
        }
    }

    pub fn input(&mut self, input: &Input, view: &View) -> Want {
        if view.busy() {
            return Want::Nothing;
        }
        if self.can_go_back(view) && (self.back.input(input) || matches!(input, Input::Key { key: Key::Escape, .. })) {
            return match (&self.moving, self.from_settings) {
                (Some(_), _) => Want::OtherVault,
                (None, true) => Want::Settings,
                (None, false) => Want::Status,
            };
        }
        if let Input::Pointer { x, y } = input {
            self.pointer = (*x, *y);
        }
        // A press on the field gives it the keys.
        if let Input::Press { pressed: true, .. } = input {
            if self.field.contains(self.pointer.0, self.pointer.1) {
                self.focus = 0;
            }
        }
        self.go.focused = self.focus == 1;
        if self.go.input(input) {
            return self.submit();
        }
        if ui::step(&mut self.focus, 2, input) {
            return Want::Nothing;
        }
        if self.focus == 0 {
            // The code is not to go onto the room's clipboard, shown or not.
            if is_copy(input) {
                return Want::Nothing;
            }
            self.field.focused = true;
            if self.field.input(input) == Some(Typed::Entered) {
                return self.submit();
            }
        }
        Want::Nothing
    }
}

impl Drop for Recover {
    fn drop(&mut self) {
        self.field.text.zeroize();
    }
}

// --- a device with biometrics, not added yet ---

/// A device with its own biometrics that the vault has reached and that does not open it yet: a
/// Mac, or a phone with a strong fingerprint sensor. A device that opens SpatiKey adds it -- it asks
/// here, and is added there, both showing the same six digits -- or the recovery code does. Until
/// then a phone may ask a holder on its network, as a device without biometrics does.
pub struct Join {
    ask: Button,
    recover: Button,
    open: Button,
    focus: usize,
}

/// What [`Join`]'s buttons do.
#[derive(Clone, Copy, PartialEq, Eq)]
enum JoinAction {
    Ask,
    Recover,
    Open,
}

impl Join {
    pub fn new() -> Join {
        Join { ask: ui::keyed_button(), recover: Button::default(), open: Button::default(), focus: 0 }
    }

    fn actions(view: &View) -> Vec<JoinAction> {
        let mut actions = Vec::new();
        if view.status.request_code.is_empty() {
            actions.push(JoinAction::Ask);
        }
        actions.push(JoinAction::Recover);
        if !view.status.approvers.is_empty() {
            actions.push(JoinAction::Open);
        }
        actions
    }

    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, view: &View) {
        let mut all = ui::page(p);
        let (me, sensor, holders) = (view.me(), view.sensor(), ui::holders_named(view.status));
        look::header(p, gl, &mut all, &format!("Open SpatiKey on {me}"), "");
        ui::foot(p, gl, &mut all, "[\u{2190}] [\u{2192}] Choose  [Enter] Go", view);
        let mut column = ui::column(all, ui::COLUMN);
        column.take_top(10.0);
        let code = &view.status.request_code;
        if code.is_empty() {
            ui::prose(
                p,
                gl,
                &mut column,
                &format!("The vault has reached {me}, but {sensor} here has no key to it yet. {holders} can give it one: ask here, then add {me} there, in SpatiKey\u{2019}s settings, with a touch. Or enter the recovery code."),
                theme::ink(),
            );
        } else {
            ui::digits(p, gl, &mut column, code);
            ui::prose(
                p,
                gl,
                &mut column,
                &format!("{me} asked to be added. On {holders}, open SpatiKey, go to Settings, and add {me} there if it shows these six digits. This screen moves on by itself once it has been added."),
                theme::ink(),
            );
        }
        if !view.status.approvers.is_empty() {
            ui::prose(p, gl, &mut column, &format!("Until then, SpatiKey here can ask {} each time.", view.mac), theme::ink_row());
        }
        column.take_top(12.0);
        let mut row = column.take_top(Button::HEIGHT);
        if let Some((since, words)) = view.waiting {
            return ui::waiting(p, gl, row, since, words);
        }
        let actions = Self::actions(view);
        self.focus = self.focus.min(actions.len() - 1);
        let ask_mac = format!("Ask {}", view.mac);
        for (at, action) in actions.iter().enumerate() {
            let (button, icon, label) = match action {
                JoinAction::Ask => (&mut self.ask, Icon::Link, "Ask to be added"),
                JoinAction::Recover => (&mut self.recover, Icon::Pencil, "Use the recovery code"),
                JoinAction::Open => (&mut self.open, Icon::Desktop, ask_mac.as_str()),
            };
            button.focused = self.focus == at;
            let width = Button::icon_width(p, gl, label);
            button.draw_icon(p, gl, row.take_left(width), icon, label);
            row.take_left(16.0);
        }
    }

    pub fn input(&mut self, input: &Input, view: &View) -> Want {
        if view.busy() {
            return Want::Nothing;
        }
        let actions = Self::actions(view);
        self.focus = self.focus.min(actions.len() - 1);
        if let Input::Key { key: Key::Left | Key::Right | Key::Tab, modifiers, .. } = input {
            let back = matches!(input, Input::Key { key: Key::Left, .. }) || modifiers.shift;
            self.focus = if back { (self.focus + actions.len() - 1) % actions.len() } else { (self.focus + 1) % actions.len() };
            return Want::Nothing;
        }
        for (at, action) in actions.iter().enumerate() {
            let button = match action {
                JoinAction::Ask => &mut self.ask,
                JoinAction::Recover => &mut self.recover,
                JoinAction::Open => &mut self.open,
            };
            button.focused = self.focus == at;
            if button.input(input) {
                return match action {
                    JoinAction::Ask => Want::AskToHold,
                    JoinAction::Recover => Want::RecoverPage,
                    JoinAction::Open => Want::Open,
                };
            }
        }
        Want::Nothing
    }
}

/// Control-C or Control-X (Command on a Mac): kept from fields holding a secret, whose text
/// would otherwise go onto the room's clipboard, which is every linked computer's.
pub fn is_copy(input: &Input) -> bool {
    matches!(input, Input::Key { key: Key::Char('c' | 'x'), modifiers, .. } if modifiers.control || modifiers.logo)
}

// --- pairing a device with a Mac ---

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// What pairing is, and the button that looks for Macs.
    Intro,
    /// The Macs that answered on this network.
    Found,
    /// The chosen Mac and this device working out the six digits: nobody is asked anything yet.
    Code,
    /// Both show the six digits: are they the same? The Mac's owner is asked the same there; after
    /// this device's yes, the Mac's is waited for.
    Compare,
}

/// A device with no Mac to ask -- the Deck, the Beam Pro -- pairing with SpatiKey on a Mac, once,
/// on the same network: both show six digits, made fresh from a number of each end's, and both
/// people say they match (docs/spatikey.md, "Pairing").
pub struct Pair {
    pub stage: Stage,
    start: Button,
    again: Button,
    back: Button,
    pub macs: Vec<Found>,
    list: List,
    pub chosen: Option<Found>,
    /// The six digits, once this device and the Mac have worked them out.
    pub code: String,
    yes: Button,
    no: Button,
    /// Whether the keys are on No: where they start each time the question is asked, since a yes
    /// given without looking would let in whatever Mac answered -- and a paired Mac is sent
    /// requests that carry passwords.
    on_no: bool,
    /// 0: the list; 1: "Look again".
    focus: usize,
}

impl Pair {
    pub fn new() -> Pair {
        Pair {
            stage: Stage::Intro,
            start: ui::keyed_button(),
            again: Button::default(),
            back: Button::default(),
            macs: Vec::new(),
            list: ui::keyed_list(),
            chosen: None,
            code: String::new(),
            yes: Button::default(),
            no: Button::default(),
            on_no: true,
            focus: 0,
        }
    }

    /// The six digits both now show: the buddy is asked whether the Mac's are these.
    pub fn digits(&mut self, code: String) {
        self.code = code;
        self.stage = Stage::Compare;
        self.on_no = true;
    }

    /// The Macs that answered: shown as a list to choose from.
    pub fn found(&mut self, macs: Vec<Found>) {
        self.macs = macs;
        self.stage = Stage::Found;
        self.list.cursor = 0;
        self.focus = if self.macs.is_empty() { 1 } else { 0 };
    }

    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, view: &View) {
        let mut all = ui::page(p);
        let me = if view.status.name.is_empty() { look::this_device().to_string() } else { view.status.name.clone() };
        let mac = self.chosen.as_ref().map_or_else(|| "a device that opens SpatiKey".to_string(), |m| m.name.clone());
        match self.stage {
            Stage::Intro => {
                look::header(p, gl, &mut all, &format!("SpatiKey on {me}"), "asks a device that opens SpatiKey");
                ui::foot(p, gl, &mut all, "[Enter] Pair with a device", view);
                let side = 150.0;
                ui::mark(p, gl, Rect::new(all.right() - side - 20.0, all.y + 30.0, side, side));
                let mut column = ui::column(all, (all.w - side - 90.0).min(ui::COLUMN));
                column.take_top(20.0);
                ui::prose(
                    p,
                    gl,
                    &mut column,
                    &format!(
                        "{me} has no fingerprint reader, so SpatiKey here asks a device that opens SpatiKey: each use is approved there with its own sensor, and only while both are on the same network. Tailscale does not count."
                    ),
                    theme::ink(),
                );
                ui::prose(
                    p,
                    gl,
                    &mut column,
                    "Pair once with SpatiKey on a device that opens it to begin. Spatiand must be running there, and both must be on the same Wi-Fi.",
                    theme::ink_row(),
                );
                column.take_top(12.0);
                let row = column.take_top(Button::HEIGHT);
                match view.waiting {
                    Some((since, words)) => ui::waiting(p, gl, row, since, words),
                    None => {
                        self.start.focused = true;
                        let width = Button::icon_width(p, gl, "Pair with a device");
                        self.start.draw_icon(p, gl, Rect { w: width, ..row }, Icon::Link, "Pair with a device");
                    }
                }
            }
            Stage::Found => {
                look::top(p, gl, &mut all, &mut self.back, "Back", Icon::Back, "Pair with a device", "");
                ui::foot(p, gl, &mut all, "[\u{2191}] [\u{2193}] Choose  [Enter] Pair  [Esc] Back", view);
                let mut column = ui::column(all, ui::COLUMN);
                let mut foot = column.take_bottom(Button::HEIGHT);
                column.take_bottom(18.0);
                match view.waiting {
                    Some((since, words)) => ui::waiting(p, gl, foot, since, words),
                    None => {
                        self.again.focused = self.focus == 1 || self.macs.is_empty();
                        let width = Button::icon_width(p, gl, "Look again");
                        self.again.draw_icon(p, gl, foot.take_left(width), Icon::Refresh, "Look again");
                    }
                }
                if self.macs.is_empty() {
                    ui::prose(
                        p,
                        gl,
                        &mut column,
                        "No device answered on this network. SpatiKey answers from inside Spatiand: start Spatiand on the device that opens SpatiKey, and put both on the same Wi-Fi. Over Tailscale it does not answer.",
                        theme::ink_row(),
                    );
                    return;
                }
                ui::prose(p, gl, &mut column, "Devices on this network with SpatiKey. Choose yours:", theme::ink_row());
                let rows: Vec<Row> = self
                    .macs
                    .iter()
                    .map(|m| Row::with(m.name.clone(), if m.paired { "paired already".to_string() } else { m.address.clone() }).icon(Icon::Desktop))
                    .collect();
                self.list.focused = self.focus == 0;
                self.list.draw(p, gl, column, &rows);
            }
            Stage::Code | Stage::Compare => {
                look::header(p, gl, &mut all, &format!("Pair with {mac}"), "");
                let asked = self.stage == Stage::Compare && view.waiting.is_none();
                let hint = if asked { "[\u{2190}] [\u{2192}] Choose  [Enter] Answer" } else { "" };
                ui::foot(p, gl, &mut all, hint, view);
                let mut column = ui::column(all, ui::COLUMN);
                column.take_top(10.0);
                if self.stage == Stage::Code {
                    ui::prose(p, gl, &mut column, &format!("Asking {mac} for the six digits both will show."), theme::ink());
                    column.take_top(8.0);
                    if let Some((since, words)) = view.waiting {
                        ui::waiting(p, gl, column.take_top(Button::HEIGHT), since, words);
                    }
                    return;
                }
                ui::digits(p, gl, &mut column, &self.code);
                if let Some((since, words)) = view.waiting {
                    ui::prose(p, gl, &mut column, &format!("They are the same here. {me} is paired once {mac} allows it too."), theme::ink());
                    column.take_top(8.0);
                    ui::waiting(p, gl, column.take_top(Button::HEIGHT), since, words);
                    return;
                }
                ui::prose(
                    p,
                    gl,
                    &mut column,
                    &format!("{mac} asks whether to let {me} use SpatiKey, and shows six digits. Are they these? Allow it there only if they are, and answer here as well."),
                    theme::ink(),
                );
                column.take_top(8.0);
                let mut row = column.take_top(Button::HEIGHT);
                let yes_w = Button::width(p, gl, "Yes, the same");
                self.yes.focused = !self.on_no;
                self.yes.draw(p, gl, row.take_left(yes_w), "Yes, the same");
                row.take_left(14.0);
                let no_w = Button::width(p, gl, "No");
                self.no.focused = self.on_no;
                self.no.draw(p, gl, row.take_left(no_w), "No");
            }
        }
    }

    pub fn input(&mut self, input: &Input, view: &View) -> Want {
        if view.busy() {
            return Want::Nothing;
        }
        match self.stage {
            Stage::Intro => {
                if self.start.input(input) {
                    return Want::Find;
                }
            }
            Stage::Found => {
                if self.back.input(input) || matches!(input, Input::Key { key: Key::Escape, .. }) {
                    self.stage = Stage::Intro;
                    return Want::Nothing;
                }
                self.again.focused = self.focus == 1 || self.macs.is_empty();
                if self.again.input(input) {
                    return Want::Find;
                }
                if matches!(input, Input::Key { key: Key::Tab, .. }) && !self.macs.is_empty() {
                    self.focus = 1 - self.focus.min(1);
                    return Want::Nothing;
                }
                self.list.focused = self.focus == 0;
                if let Some(chosen) = self.list.input(input) {
                    if let Some(mac) = self.macs.get(chosen).cloned() {
                        self.code.clear();
                        self.chosen = Some(mac.clone());
                        self.stage = Stage::Code;
                        self.on_no = true;
                        return Want::PairWith(mac);
                    }
                }
            }
            Stage::Code => {}
            Stage::Compare => {
                let Some(mac) = self.chosen.clone() else { return Want::Nothing };
                if let Input::Key { key: Key::Left | Key::Right | Key::Tab | Key::Up | Key::Down, .. } = input {
                    self.on_no = !self.on_no;
                    return Want::Nothing;
                }
                self.yes.focused = !self.on_no;
                self.no.focused = self.on_no;
                if self.yes.input(input) {
                    return Want::PairConfirm(mac.fp, true);
                }
                if self.no.input(input) || matches!(input, Input::Key { key: Key::Escape, .. }) {
                    return Want::PairConfirm(mac.fp, false);
                }
            }
        }
        Want::Nothing
    }
}

// --- locked ---

/// The vault is shut: one button to open it, by Touch ID here or by asking the Mac.
pub struct Locked {
    open: Button,
    recover: Button,
    other: Button,
    /// Which of its actions has the keys.
    focus: usize,
}

/// What [`Locked`]'s buttons do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LockedAction {
    Open,
    /// The recovery code, once the fingers enrolled have changed.
    Recover,
    /// The choice between two vaults, while another has arrived.
    Other,
}

impl Locked {
    pub fn new() -> Locked {
        Locked { open: ui::keyed_button(), recover: Button::default(), other: Button::default(), focus: 0 }
    }

    fn actions(view: &View) -> Vec<LockedAction> {
        let mut actions = vec![LockedAction::Open];
        if view.fingers_changed && view.on_mac() {
            actions.push(LockedAction::Recover);
        }
        if view.status.other_vault.is_some() {
            actions.push(LockedAction::Other);
        }
        actions
    }

    fn label(view: &View) -> String {
        if view.status.opens_here || view.on_mac() {
            // The sensor of this device, by its name: a phone holding the vault has no Touch ID.
            format!("Open with {}", view.sensor())
        } else {
            format!("Ask {}", view.mac)
        }
    }

    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, view: &View) {
        let mut all = ui::page(p);
        look::header(p, gl, &mut all, "SpatiKey", "locked");
        let label = Self::label(view);
        let actions = Self::actions(view);
        self.focus = self.focus.min(actions.len() - 1);
        let faces: Vec<(Icon, &str)> = actions
            .iter()
            .map(|action| match action {
                LockedAction::Open => (if view.on_mac() { Icon::Lock } else { Icon::Desktop }, label.as_str()),
                LockedAction::Recover => (Icon::Pencil, "Use the recovery code"),
                LockedAction::Other => (Icon::Info, "Choose a vault"),
            })
            .collect();
        let choose = if actions.len() > 1 { "[\u{2190}] [\u{2192}] Choose  " } else { "" };
        ui::foot(p, gl, &mut all, &format!("{choose}[Enter] {}", faces[self.focus].1), view);
        // The mark, the button and the words under it, a little above the middle.
        let side = 168.0;
        let near_lines = if view.on_mac() { 0.0 } else { view.status.approvers.len() as f32 * 64.0 };
        let tall = side + 48.0 + Button::HEIGHT + 34.0 + theme::DETAIL_EM * 3.2 + near_lines;
        all.take_top(((all.h - tall) * 0.4).max(20.0));
        ui::mark(p, gl, Rect::new(all.x + (all.w - side) * 0.5, all.y, side, side));
        all.take_top(side + 48.0);
        let row = all.take_top(Button::HEIGHT);
        match view.waiting {
            Some((since, words)) => ui::waiting_centred(p, gl, row, since, words),
            None => {
                let widths: Vec<f32> = faces.iter().map(|(_, said)| Button::icon_width(p, gl, said)).collect();
                let whole = widths.iter().sum::<f32>() + 16.0 * (widths.len() - 1) as f32;
                let mut x = row.x + (row.w - whole) * 0.5;
                for (at, (action, (icon, said))) in actions.iter().zip(faces).enumerate() {
                    let button = match action {
                        LockedAction::Open => &mut self.open,
                        LockedAction::Recover => &mut self.recover,
                        LockedAction::Other => &mut self.other,
                    };
                    button.focused = self.focus == at;
                    button.draw_icon(p, gl, Rect { x, w: widths[at], ..row }, icon, said);
                    x += widths[at] + 16.0;
                }
            }
        }
        all.take_top(34.0);
        let column = Rect { x: all.x + (all.w - all.w.min(980.0)) * 0.5, w: all.w.min(980.0), ..all };
        let mut column = column;
        if let Some(other) = &view.status.other_vault {
            let said = format!("Another vault has arrived from {}. {} still opens its own: choose which of the two it is to open.", ui::maker(other), view.me());
            centred(p, gl, &mut column, &said, look::trouble());
        }
        if view.on_mac() {
            centred(p, gl, &mut column, "One touch opens SpatiKey in this window. It closes again when the window does, or when it sits unused.", theme::ink_hint());
            return;
        }
        centred(p, gl, &mut column, &format!("Each use is approved with {} on {}.", view.there_sensor(), view.mac), theme::ink_hint());
        column.take_top(6.0);
        for approver in &view.status.approvers {
            let me = if view.status.name.is_empty() { "this device".to_string() } else { view.status.name.clone() };
            let (said, dot) = if approver.near {
                (format!("{} answered on this network just now.", approver.name), look::TEAL)
            } else {
                (
                    format!("{} did not answer on this network. It must be awake, running Spatiand, and on the same Wi-Fi as {me}. Tailscale does not count.", approver.name),
                    look::trouble(),
                )
            };
            let (w, h) = p.measure_left(gl, &said, theme::DETAIL_EM, column.w - 40.0);
            let x = column.x + (column.w - w - 26.0) * 0.5;
            p.fill(gl, Rect::new(x, column.y + theme::DETAIL_EM * 0.45, 12.0, 12.0), 6.0, dot);
            p.text_left(gl, &said, x + 26.0, column.y, theme::DETAIL_EM, column.w - 40.0, theme::ink_detail());
            column.take_top(h + 10.0);
        }
    }

    pub fn input(&mut self, input: &Input, view: &View) -> Want {
        if view.busy() {
            return Want::Nothing;
        }
        let actions = Self::actions(view);
        self.focus = self.focus.min(actions.len() - 1);
        if let Input::Key { key: key @ (Key::Left | Key::Right | Key::Tab), modifiers, .. } = input {
            let back = matches!(key, Key::Left) || modifiers.shift;
            self.focus = if back { (self.focus + actions.len() - 1) % actions.len() } else { (self.focus + 1) % actions.len() };
            return Want::Nothing;
        }
        for (at, action) in actions.iter().enumerate() {
            let button = match action {
                LockedAction::Open => &mut self.open,
                LockedAction::Recover => &mut self.recover,
                LockedAction::Other => &mut self.other,
            };
            button.focused = self.focus == at;
            if button.input(input) {
                return match action {
                    LockedAction::Open => Want::Open,
                    LockedAction::Recover => Want::RecoverPage,
                    LockedAction::Other => Want::OtherVault,
                };
            }
        }
        Want::Nothing
    }
}

// --- two vaults ---

/// Another vault, set up apart, has arrived from a linked device, and the folder the devices share names
/// it (docs/spatikey.md, "2026-12-28: each holder keeps its own vault"). This device goes on opening its
/// own; here the buddy says which of the two it is to be. Nothing is done before.
pub struct TwoVaults {
    back: Button,
    keep: Button,
    go: Button,
    /// Opened from settings, where Back leads; otherwise to the locked screen.
    from_settings: bool,
    /// 0: keep this one; 1: move to the other.
    focus: usize,
}

impl TwoVaults {
    pub fn new(from_settings: bool) -> TwoVaults {
        TwoVaults { back: Button::default(), keep: ui::keyed_button(), go: Button::default(), from_settings, focus: 0 }
    }

    pub fn draw(&mut self, p: &mut Painter, gl: &Gl, view: &View) {
        let mut all = ui::page(p);
        look::top(p, gl, &mut all, &mut self.back, "Back", Icon::Back, "Two vaults", "");
        ui::foot(p, gl, &mut all, "[\u{2190}] [\u{2192}] Choose  [Enter] Go  [Esc] Back", view);
        let mut column = ui::column(all, ui::COLUMN);
        column.take_top(10.0);
        let me = view.me();
        let Some(other) = &view.status.other_vault else {
            return ui::prose(p, gl, &mut column, &format!("There is one vault again, and {me} opens it."), theme::ink());
        };
        let from = ui::maker(other);
        for (said, ink) in [
            (format!("Another vault has arrived from {from}, set up there {}. {me} goes on opening its own, and nothing is changed until you choose.", ui::date(other.created)), theme::ink()),
            (format!("Keep this vault: it goes back to every device you have linked. {from} is then asked the same, or, with an older Spatiand, asks for this vault\u{2019}s recovery code."), theme::ink_row()),
            (format!("Move to the other: from then on {me} opens the vault from {from}, with that vault\u{2019}s recovery code, and its own no more."), theme::ink_row()),
            ("Neither deletes a password, and neither carries one over: what is only in the vault you leave is to be added again in the other.".to_string(), theme::ink_row()),
        ] {
            ui::prose(p, gl, &mut column, &said, ink);
        }
        column.take_top(12.0);
        let mut row = column.take_top(Button::HEIGHT);
        if let Some((since, words)) = view.waiting {
            return ui::waiting(p, gl, row, since, words);
        }
        for (at, (button, icon, label)) in [(&mut self.keep, Icon::Lock, "Keep this vault"), (&mut self.go, Icon::Forward, "Move to the other")].into_iter().enumerate() {
            button.focused = self.focus == at;
            let width = Button::icon_width(p, gl, label);
            button.draw_icon(p, gl, row.take_left(width), icon, label);
            row.take_left(16.0);
        }
    }

    pub fn input(&mut self, input: &Input, view: &View) -> Want {
        if view.busy() {
            return Want::Nothing;
        }
        if self.back.input(input) || matches!(input, Input::Key { key: Key::Escape, .. }) {
            return if self.from_settings { Want::Settings } else { Want::Status };
        }
        let Some(other) = &view.status.other_vault else { return Want::Nothing };
        if matches!(input, Input::Key { key: Key::Left | Key::Right | Key::Tab | Key::Up | Key::Down, .. }) {
            self.focus = 1 - self.focus.min(1);
            return Want::Nothing;
        }
        self.keep.focused = self.focus == 0;
        self.go.focused = self.focus == 1;
        if self.keep.input(input) {
            return Want::KeepVault(other.id.clone());
        }
        if self.go.input(input) {
            return Want::MovePage(other.id.clone());
        }
        Want::Nothing
    }
}

/// Words centred in `column`, line by line, taken off its top.
fn centred(p: &mut Painter, gl: &Gl, column: &mut Rect, text: &str, color: spatiand_app::ui::Color) {
    let (w, h) = p.measure(gl, text, theme::DETAIL_EM, column.w);
    p.text(gl, text, column.x + (column.w - w) * 0.5, column.y, theme::DETAIL_EM, column.w, color);
    column.take_top(h + 12.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: Key) -> Input {
        Input::Key { key, text: None, modifiers: Default::default(), letter: None }
    }

    /// While another vault has arrived, the locked screen offers the choice beside opening its own, and
    /// each answer to it asks for what it says, of the vault that was shown.
    #[test]
    fn two_vaults_are_a_choice_and_the_first_button_still_opens_this_one() {
        use spatikey_core::wire::{OtherVault, StatusAnswer};
        let other = OtherVault { code: spatikey_core::wire::Code::AnotherVault, message: String::new(), id: "0123456789abcdef".into(), by: "studioMac".into(), created: 1 };
        let mut status = StatusAnswer { vault: true, opens_here: true, kind: "mac-touch-id".into(), other_vault: Some(other), ..StatusAnswer::default() };
        fn view(status: &StatusAnswer) -> View<'_> {
            View { status, mac: "", entries: &[], settings: Default::default(), waiting: None, trouble: None, said: None, target: None, devices: None, fingers_changed: false }
        }
        let mut locked = Locked::new();
        assert!(matches!(locked.input(&key(Key::Enter), &view(&status)), Want::Open));
        locked.input(&key(Key::Right), &view(&status));
        assert!(matches!(locked.input(&key(Key::Enter), &view(&status)), Want::OtherVault));
        let mut page = TwoVaults::new(false);
        assert!(matches!(page.input(&key(Key::Enter), &view(&status)), Want::KeepVault(id) if id == "0123456789abcdef"));
        page.input(&key(Key::Right), &view(&status));
        assert!(matches!(page.input(&key(Key::Enter), &view(&status)), Want::MovePage(id) if id == "0123456789abcdef"));
        assert!(matches!(page.input(&key(Key::Escape), &view(&status)), Want::Status));
        assert!(matches!(TwoVaults::new(true).input(&key(Key::Escape), &view(&status)), Want::Settings));
        // The other's code is asked for as the other's, and Back goes to the choice.
        let mut code = Recover::moving("0123456789abcdef".into());
        code.field.set("7KQ2M");
        assert!(matches!(code.input(&key(Key::Enter), &view(&status)), Want::MoveVault { other, code } if other == "0123456789abcdef" && code.as_str() == "7KQ2M"));
        assert!(matches!(code.input(&key(Key::Escape), &view(&status)), Want::OtherVault));
        // One vault: nothing to choose, and nothing that asks.
        status.other_vault = None;
        locked.input(&key(Key::Right), &view(&status));
        assert!(matches!(locked.input(&key(Key::Enter), &view(&status)), Want::Open));
        assert!(matches!(page.input(&key(Key::Enter), &view(&status)), Want::Nothing));
    }

    /// Enter on "Saved it", pressed again (or held), is not also the yes to "is it saved?".
    #[test]
    fn the_question_after_the_code_starts_on_the_answer_that_changes_nothing() {
        let mut shown = ShowCode::new(Zeroizing::new("7KQ2M-X9D4F-H3TNB-W6PZR-0CJ8V".into()), After::Settings);
        assert!(matches!(shown.input(&key(Key::Enter)), Want::Nothing));
        assert!(shown.asking);
        assert!(matches!(shown.input(&key(Key::Enter)), Want::Nothing), "a second Enter shows the code again");
        assert!(!shown.asking);
        shown.input(&key(Key::Enter));
        shown.input(&key(Key::Right));
        match shown.input(&key(Key::Enter)) {
            Want::CodeSaved { after: After::Settings, code } => assert_eq!(code.as_str(), "7KQ2M-X9D4F-H3TNB-W6PZR-0CJ8V"),
            _ => panic!("chosen, yes is yes"),
        }
    }
}
