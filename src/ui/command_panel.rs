//! The box for typed git commands, and what they print.

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::theme::{MONO, palette};
use super::window::MainWindow;
use crate::git::command::{ParseError, parse};

actions!(gitgui, [PreviousCommand, NextCommand]);

const CONTEXT: &str = "CommandBox";

pub(super) fn bind_keys(cx: &mut App) {
    let inside = Some("CommandBox > Input");
    cx.bind_keys([
        KeyBinding::new("up", PreviousCommand, inside),
        KeyBinding::new("down", NextCommand, inside),
    ]);
}

pub(super) struct CommandPanel {
    input: Entity<InputState>,
    output: Entity<TextareaState>,
    /// Version of the transcript that `output` holds.
    shown: u64,
    /// Why the typed text can't run.
    problem: Option<&'static str>,
    history: Vec<String>,
    /// Place in the history while going through it.
    recalled: Option<usize>,
    _subscription: Subscription,
}

impl CommandPanel {
    pub(super) fn new(window: &mut Window, cx: &mut Context<MainWindow>) -> CommandPanel {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("log --oneline -5"));
        let output = cx.new(|cx| TextareaState::new(window, cx));
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this: &mut MainWindow, _, event, window, cx| match event {
                InputEvent::Change => {
                    this.command.problem = None;
                    this.command.recalled = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.submit_command(window, cx),
                _ => {}
            },
        );
        CommandPanel {
            input,
            output,
            shown: 0,
            problem: None,
            history: Vec::new(),
            recalled: None,
            _subscription: subscription,
        }
    }
}

impl MainWindow {
    fn submit_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.read(cx).busy.is_some() {
            return;
        }
        let text = self.command.input.read(cx).value().trim().to_string();
        let args = match parse(&text) {
            Ok(args) => args,
            Err(error) => {
                self.command.problem = match error {
                    ParseError::Empty => None,
                    ParseError::UnclosedQuote => Some("A quote is missing its other half."),
                    ParseError::ShellSyntax(_) => Some(
                        "Only git commands work here. Pipes and other shell features aren't \
                         supported.",
                    ),
                };
                cx.notify();
                return;
            }
        };
        if self.command.history.last() != Some(&text) {
            self.command.history.push(text);
        }
        self.command.recalled = None;
        self.command
            .input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.state
            .update(cx, |state, cx| state.check_and_run(args, cx));
    }

    fn recall(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let panel = &mut self.command;
        let end = panel.history.len();
        let at = panel.recalled.unwrap_or(end);
        let at = match back {
            true => at.saturating_sub(1),
            false => (at + 1).min(end),
        };
        panel.recalled = Some(at);
        let text = panel.history.get(at).cloned().unwrap_or_default();
        panel
            .input
            .update(cx, |input, cx| input.set_value(text, window, cx));
    }

    /// Brings the panel up to date and scrolls to the newest line.
    pub(super) fn show_transcript(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let transcript = &self.state.read(cx).transcript;
        if transcript.version == self.command.shown {
            return;
        }
        self.command.shown = transcript.version;
        let text = transcript.text();
        self.command.output.update(cx, |output, cx| {
            output.set_value(text, window, cx);
            // Moving the cursor there would take the focus from the command box.
            output.set_scroll_offset(point(px(0.), Pixels::MIN), cx);
        });
    }

    pub(super) fn command_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let state = self.state.read(cx);
        let (running, busy) = (state.command_running(), state.busy.is_some());
        let button = match running {
            true => Button::new("stop")
                .small()
                .label("Stop")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |state, _| state.stop_command());
                })),
            false => Button::new("run")
                .small()
                .label("Run")
                .child(Kbd::label("↵"))
                .disabled(busy)
                .on_click(cx.listener(|this, _, window, cx| this.submit_command(window, cx))),
        };
        v_flex()
            .size_full()
            .bg(palette.panel)
            .border_t_1()
            .border_color(palette.line)
            .child(
                div().flex_1().min_h_0().child(
                    Textarea::new(&self.command.output)
                        .aria_label("Output of git commands")
                        .readonly(true)
                        .appearance(false)
                        .h_full()
                        .font_family(MONO)
                        .text_size(px(12.))
                        .text_color(palette.muted),
                ),
            )
            .when_some(self.command.problem, |panel, problem| {
                panel.child(
                    div()
                        .id("command-problem")
                        .role(Role::Alert)
                        .aria_label(problem)
                        .test_support()
                        .px(px(12.))
                        .py(px(5.))
                        .text_color(palette.danger)
                        .child(problem),
                )
            })
            .child(
                h_flex()
                    .key_context(CONTEXT)
                    .on_action(cx.listener(|this, _: &PreviousCommand, window, cx| {
                        this.recall(true, window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &NextCommand, window, cx| {
                        this.recall(false, window, cx);
                    }))
                    .flex_none()
                    .h(px(38.))
                    .pl(px(12.))
                    .pr(px(8.))
                    .gap(px(8.))
                    .bg(palette.background)
                    .border_t_1()
                    .border_color(palette.line)
                    .child(
                        div()
                            .font_family(MONO)
                            .font_medium()
                            .text_color(palette.accent)
                            .child("git"),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.command.input)
                                .id("command")
                                .aria_label("Git command")
                                .appearance(false)
                                .small()
                                .px_0()
                                .font_family(MONO)
                                .text_size(px(12.5)),
                        ),
                    )
                    .child(button),
            )
    }
}
