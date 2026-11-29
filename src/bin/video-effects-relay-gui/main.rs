//! Settings and preview window for the video-effects-relay daemon, styled like the
//! quickshell bar's menus.
//!
//! Changes settings over D-Bus (see [`relay`]); the daemon must be running,
//! and the window says so when it isn't. The live preview of the virtual
//! camera is always on.

mod preview;
mod relay;
mod theme;
mod widgets;

use std::{
    cell::Cell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    App, Context, ElementId, IntoElement, KeyBinding, LinuxWindowBackground, ObjectFit, QuitMode,
    Render, RenderImage, SharedString, StyledImage, Task, TitlebarOptions, Window, WindowBounds,
    WindowDecorations, WindowOptions, actions, div, img, prelude::*, px, rgb, size,
};
use video_effects_relay::{BLUR_RADIUS_RANGE, EffectChoice, ModelChoice};

use preview::Preview;
use relay::{Command, RelayClient, RelayState};
use widgets::{OnSlide, control_row, heading, info_row, note, segmented, slider, switch};

actions!(video_effects_relay, [Quit]);

fn main() {
    gpui_platform::application().with_quit_mode(QuitMode::LastWindowClosed).run(|cx: &mut App| {
        // There is only one window, so closing it is quitting.
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.bind_keys([KeyBinding::new("ctrl-q", Quit, None), KeyBinding::new("ctrl-w", Quit, None)]);

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(size(px(380.), px(780.)), cx)),
            titlebar: Some(TitlebarOptions { title: Some("Video Effects Relay".into()), ..Default::default() }),
            app_id: Some("video-effects-relay".into()),
            // Hyprland tiles it: gpui always gives Wayland a maximum size,
            // so the window can't ask to float by fixing its size. A window
            // rule (`float, class:^(video-effects-relay)$`) floats it.
            linux_window_background: LinuxWindowBackground::Blurred,
            window_decorations: Some(WindowDecorations::Server),
            ..Default::default()
        };
        cx.open_window(options, |_, cx| cx.new(VideoEffectsRelay::new)).expect("opening the window");
        cx.activate(true);
    });
}

/// How often to retry a preview that has given up.
const RETRY_INTERVAL: Duration = Duration::from_secs(1);

/// Background colours offered as swatches: greys, then chroma-key green and
/// blue and a few muted ones.
const SWATCHES: [[u8; 3]; 8] = [
    [0, 0, 0],
    [40, 40, 40],
    [128, 128, 128],
    [255, 255, 255],
    [0, 177, 64],
    [0, 71, 187],
    [46, 58, 89],
    [92, 64, 51],
];

struct VideoEffectsRelay {
    relay: RelayClient,
    preview: Preview,
    /// Wakes the UI from the D-Bus and preview threads.
    wake: async_channel::Sender<()>,
    _woken: Task<()>,
    _retry: Task<()>,
    /// Whether the daemon was reachable at the last render.
    connected: bool,
    /// When the preview was last started.
    preview_started: Instant,
    /// The frame on screen, uploaded to the GPU.
    frame: Option<Arc<RenderImage>>,
    frames: FrameCounter,
    /// Whether the camera list is unfolded.
    camera_open: bool,
    /// Blur radius and background colour the user picked, which the daemon
    /// may not report yet. These are sent as they change (while dragging),
    /// so they're shown instead of the daemon's values until it catches up.
    blur_edit: Pending<f32>,
    color_edit: Pending<[u8; 3]>,
    /// The smoothing slider's value while it is being dragged; sent to the
    /// daemon when the drag ends, rather than on every move.
    smoothing_edit: Option<f64>,
    /// Whether each slider is being dragged.
    blur_drag: Rc<Cell<bool>>,
    smoothing_drag: Rc<Cell<bool>>,
    color_drags: [Rc<Cell<bool>>; 3],
}

impl VideoEffectsRelay {
    fn new(cx: &mut Context<Self>) -> Self {
        // A burst of wake-ups while the UI is busy needs only one render.
        let (wake, woken) = async_channel::bounded::<()>(1);
        let woken = cx.spawn(async move |this, cx| {
            while woken.recv().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        // The preview doesn't fall back to other cameras, so one started
        // before the daemon's virtual camera existed gives up; try again
        // while the daemon is up. (The daemon's D-Bus name can appear a
        // moment before its camera does, so starting once when the daemon
        // appears isn't enough.)
        let retry = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(RETRY_INTERVAL).await;
                if this.update(cx, |this, _| this.retry_preview()).is_err() {
                    break;
                }
            }
        });
        Self {
            relay: RelayClient::start(waker(&wake)),
            preview: Preview::start(waker(&wake)),
            wake,
            _woken: woken,
            _retry: retry,
            connected: false,
            preview_started: Instant::now(),
            frame: None,
            frames: FrameCounter::default(),
            camera_open: false,
            blur_edit: Pending::default(),
            color_edit: Pending::default(),
            smoothing_edit: None,
            blur_drag: Rc::default(),
            smoothing_drag: Rc::default(),
            color_drags: Default::default(),
        }
    }

    /// Restart the preview if it has given up while the daemon is running.
    fn retry_preview(&mut self) {
        let stopped = self.preview.shared.lock().unwrap().stopped;
        if stopped && self.connected && self.preview_started.elapsed() >= RETRY_INTERVAL {
            let old = std::mem::replace(&mut self.preview, Preview::start(waker(&self.wake)));
            old.stop();
            self.preview_started = Instant::now();
        }
    }

    /// Follow the daemon coming and going, and take the newest frame.
    fn sync(&mut self, connected: bool, window: &mut Window) {
        if connected != self.connected {
            self.connected = connected;
            if !connected {
                // The virtual camera went with the daemon.
                self.drop_frame(window);
            }
        }
        let frame = self.preview.shared.lock().unwrap().frame.take();
        if let Some(frame) = frame {
            self.frames.tick();
            if let Some(old) = self.frame.replace(frame) {
                // Every frame is a new image: free the last one's space in
                // the GPU's image atlas, or it grows by a frame each time.
                let _ = window.drop_image(old);
            }
        }
    }

    fn drop_frame(&mut self, window: &mut Window) {
        if let Some(old) = self.frame.take() {
            let _ = window.drop_image(old);
        }
    }

    fn send(&self, command: Command) {
        self.relay.send(command);
    }

    fn preview_view(&self) -> impl IntoElement {
        let status = self.preview.shared.lock().unwrap().status.clone();
        let (ratio, content) = match &self.frame {
            Some(frame) => {
                let size = frame.size(0);
                let ratio = size.width.0 as f32 / size.height.0.max(1) as f32;
                (ratio, img(frame.clone())
                        .size_full()
                        .rounded(theme::BUTTON_RADIUS)
                        .object_fit(ObjectFit::Contain)
                        .into_any_element())
            }
            None => (16. / 9., note(status).into_any_element()),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .w_full()
                    .aspect_ratio(ratio)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme::BUTTON_RADIUS)
                    .overflow_hidden()
                    .bg(theme::surface())
                    .child(content),
            )
            .when(self.frame.is_some(), |d| {
                d.child(div().flex().justify_end().child(note(format!("{:.0} fps", self.frames.fps))))
            })
    }

    fn camera_view(&self, state: &RelayState, cx: &mut Context<Self>) -> impl IntoElement {
        let label = if state.camera.is_empty() { "None".to_string() } else { state.camera.clone() };
        let entries = std::iter::once((String::new(), "None".to_string())).chain(state.sources.iter().map(
            |(name, is_camera)| {
                let text = if *is_camera { name.clone() } else { format!("{name} (not a camera)") };
                (name.clone(), text)
            },
        ));
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(widgets::pill_button(
                "camera",
                label,
                if self.camera_open { "▴" } else { "▾" },
                cx.listener(|this, _, _, cx| {
                    this.camera_open = !this.camera_open;
                    cx.notify();
                }),
            ))
            .when(self.camera_open, |d| {
                d.children(entries.enumerate().map(|(i, (name, text))| {
                    let chosen = name == state.camera;
                    widgets::list_entry(
                        ElementId::NamedInteger("source".into(), i as u64),
                        text,
                        chosen,
                        cx.listener(move |this, _, _, cx| {
                            if !chosen {
                                this.send(Command::Camera(name.clone()));
                            }
                            this.camera_open = false;
                            cx.notify();
                        }),
                    )
                }))
            })
    }

    fn effect_view(&mut self, state: &RelayState, cx: &mut Context<Self>) -> impl IntoElement {
        const EFFECTS: [EffectChoice; 3] = [EffectChoice::None, EffectChoice::Blur, EffectChoice::Color];
        let this = cx.entity().downgrade();
        let on_effect = Rc::new(move |i: usize, _: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, _| this.send(Command::Effect(EFFECTS[i])));
        });
        let selected = EFFECTS.iter().position(|e| Some(*e) == state.effect);
        let failed = state.error.is_some();

        let mut column = div()
            .flex()
            .flex_col()
            .gap(theme::SPACING)
            .child(heading("Effect"))
            .child(segmented("effect", &["None", "Blur", "Color"], selected, on_effect));

        match state.effect {
            Some(EffectChoice::Blur) => {
                let radius = self.blur_edit.show(state.blur_radius as f32, failed);
                let (min, max) = (*BLUR_RADIUS_RANGE.start() as f32, *BLUR_RADIUS_RANGE.end() as f32);
                // Logarithmic: small radii need the finer control.
                let position = (radius / min).ln() / (max / min).ln();
                let on_slide = self.slide(cx, move |this, at, _| {
                    let radius = min * (max / min).powf(at);
                    this.blur_edit.0 = Some(radius);
                    this.send(Command::BlurRadius(radius as f64));
                });
                column = column
                    .child(info_row("Blur", format!("{radius:.2} %")))
                    .child(slider(position, self.blur_drag.clone(), on_slide))
                    .child(note("How far the background is smeared, as a share of the picture's height"));
            }
            Some(EffectChoice::Color) => {
                let color = self.color_edit.show(state.background_color, failed);
                column = column.child(div().flex().justify_between().children(SWATCHES.iter().enumerate().map(
                    |(i, swatch)| {
                        let swatch = *swatch;
                        widgets::swatch(
                            ElementId::NamedInteger("swatch".into(), i as u64),
                            gpui::rgb_to_hsla(rgb(u32::from_be_bytes([0, swatch[0], swatch[1], swatch[2]]))),
                            swatch == color,
                            cx.listener(move |this, _, _, cx| {
                                this.color_edit.0 = Some(swatch);
                                this.send(Command::BackgroundColor(swatch));
                                cx.notify();
                            }),
                        )
                    },
                )));
                for (channel, name) in ["Red", "Green", "Blue"].into_iter().enumerate() {
                    let on_slide = self.slide(cx, move |this, at, state_color| {
                        let mut color = this.color_edit.0.unwrap_or(state_color);
                        color[channel] = (at * 255.0).round() as u8;
                        this.color_edit.0 = Some(color);
                        this.send(Command::BackgroundColor(color));
                    });
                    column = column.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::SPACING)
                            .child(div().w(px(44.)).text_color(theme::dim()).child(name))
                            .child(div().flex_1().child(slider(
                                color[channel] as f32 / 255.0,
                                self.color_drags[channel].clone(),
                                on_slide,
                            )))
                            .child(div().w(px(28.)).flex().justify_end().child(color[channel].to_string())),
                    );
                }
            }
            _ => {}
        }
        column
    }

    /// A slider callback that runs `f` on this view with the new position
    /// and the colour the daemon reports, while dragging and at the end.
    fn slide(&self, cx: &mut Context<Self>, f: impl Fn(&mut Self, f32, [u8; 3]) + 'static) -> OnSlide {
        let this = cx.entity().downgrade();
        Rc::new(move |at, _, _, cx| {
            let _ = this.update(cx, |this, cx| {
                let color = this.relay.state.lock().unwrap().background_color;
                f(this, at, color);
                cx.notify();
            });
        })
    }

    fn matte_view(&mut self, state: &RelayState, cx: &mut Context<Self>) -> impl IntoElement {
        const MODELS: [ModelChoice; 2] = [ModelChoice::Rvm, ModelChoice::Selfie];
        let this = cx.entity().downgrade();
        let on_model = Rc::new(move |i: usize, _: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, _| this.send(Command::Model(MODELS[i])));
        });
        let selected = MODELS.iter().position(|m| Some(*m) == state.model);
        let reuse = state.reuse_matte;

        let selfie = state.model == Some(ModelChoice::Selfie);
        let smoothing = self.smoothing_edit.unwrap_or(state.selfie_smoothing);
        let this = cx.entity().downgrade();
        let on_smoothing: OnSlide = Rc::new(move |at, done, _, cx| {
            let _ = this.update(cx, |this, cx| {
                let value = (at as f64 * 0.95 * 100.0).round() / 100.0;
                if done {
                    this.smoothing_edit = None;
                    this.send(Command::SelfieSmoothing(value));
                } else {
                    this.smoothing_edit = Some(value);
                }
                cx.notify();
            });
        });

        div()
            .flex()
            .flex_col()
            .gap(theme::SPACING)
            .child(heading("Model"))
            .child(segmented("model", &["RVM", "Selfie"], selected, on_model))
            .child(control_row(
                "Reuse previous matte",
                switch(
                    "reuse",
                    reuse,
                    cx.listener(move |this, _, _, _| this.send(Command::ReuseMatte(!reuse))),
                ),
            ))
            .child(note("Lower latency, but the edges lag a frame behind"))
            .when(selfie, |d| {
                d.child(info_row("Smoothing", format!("{smoothing:.2}")))
                    .child(slider((smoothing / 0.95) as f32, self.smoothing_drag.clone(), on_smoothing))
                    .child(note("How strongly the mask is smoothed over time where the image is still"))
            })
    }

    fn performance_view(&self, state: &RelayState) -> impl IntoElement {
        let stats = &state.stats;
        div()
            .flex()
            .flex_col()
            .gap(theme::SPACING)
            .child(heading("Performance"))
            .when(stats.fps == 0.0, |d| d.child(note("Not streaming: nothing is reading from the virtual camera.")))
            .when(stats.fps != 0.0, |d| {
                d.child(info_row("Frame rate", format!("{:.1} fps", stats.fps)))
                    .child(info_row("Latency", format!("{:.2} ms", stats.latency_ms)))
                    .children(stats.stages.iter().map(|(stage, ms)| {
                        div()
                            .pl(px(12.))
                            .text_size(theme::SMALL_FONT_SIZE)
                            .child(info_row(SharedString::from(stage.clone()), format!("{ms:.2} ms")))
                    }))
            })
            .when(!stats.backend.is_empty(), |d| d.child(note(format!("Processing on the {}", stats.backend))))
    }
}

impl Render for VideoEffectsRelay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.relay.state.lock().unwrap().clone();
        self.sync(state.connected, window);

        // The window fills with the menu colour; the content keeps to a
        // menu's width however wide the window is (tiled, say).
        let window_fill = div()
            .id("window")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .justify_center()
            .items_start()
            .bg(theme::menu())
            .font_family(theme::FONT)
            .text_size(theme::FONT_SIZE)
            .text_color(theme::text());
        let mut panel = div()
            .w_full()
            .max_w(theme::MAX_WIDTH)
            .flex_none()
            .flex()
            .flex_col()
            .gap(theme::SPACING)
            .p(theme::PADDING)
            .child(self.preview_view());

        if !state.connected {
            return window_fill.child(panel.child(note("The video-effects-relay daemon isn't running.")));
        }

        panel = panel
            .child(divider())
            .child(heading("Camera"))
            .child(self.camera_view(&state, cx))
            .child(divider())
            .child(self.effect_view(&state, cx));
        if state.effect.is_some_and(EffectChoice::needs_matte) {
            panel = panel.child(divider()).child(self.matte_view(&state, cx));
        }
        if let Some(error) = &state.error {
            panel = panel.child(div().text_color(theme::bad()).child(error.clone()));
        }
        window_fill.child(panel.child(divider()).child(self.performance_view(&state)))
    }
}

/// Faint line between sections.
fn divider() -> impl IntoElement {
    div().flex_none().h(px(1.)).my(px(2.)).bg(theme::border())
}

/// A callback for the worker threads that schedules a render.
fn waker(wake: &async_channel::Sender<()>) -> impl Fn() + Send + Sync + 'static {
    let wake = wake.clone();
    move || {
        let _ = wake.try_send(());
    }
}

/// A value the user set that the daemon may not report yet.
struct Pending<T>(Option<T>);

impl<T> Default for Pending<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: Copy + PartialEq> Pending<T> {
    /// What to show, given what the daemon reports: the pending value until
    /// the daemon reports it (or reports an error instead).
    fn show(&mut self, actual: T, failed: bool) -> T {
        if failed || self.0 == Some(actual) {
            self.0 = None;
        }
        self.0.unwrap_or(actual)
    }
}

/// Counts preview frames to show the rate they arrive at.
#[derive(Default)]
struct FrameCounter {
    count: u32,
    since: Option<Instant>,
    fps: f64,
}

impl FrameCounter {
    fn tick(&mut self) {
        let since = *self.since.get_or_insert_with(Instant::now);
        self.count += 1;
        let elapsed = since.elapsed().as_secs_f64();
        if elapsed >= 1.0 {
            self.fps = self.count as f64 / elapsed;
            *self = Self { fps: self.fps, ..Self::default() };
        }
    }
}
