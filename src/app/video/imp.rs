use gdk_wayland::{WaylandDisplay, wayland_client::Proxy};
use gtk::{
    gdk::GLContext,
    glib::{self, Propagation, Properties, Variant, clone, subclass::Signal},
    prelude::*,
    subclass::prelude::*,
};
use libmpv2::{
    Error, Format, Mpv, SetData,
    events::{Event, PropertyData},
    mpv_end_file_reason,
    render::{OpenGLInitParams, RenderContext, RenderParam, RenderParamApiType},
};
use std::{cell::{Cell, RefCell}, env, ffi::{CStr, CString, OsStr}, os::raw::c_void, sync::OnceLock, time::{Duration, Instant}};
use tracing::{error, info};

use crate::spawn_local;

// The Rust epoxy crate exposes a fixed registry of dispatch stubs. Use EGL's
// resolver, as in the validated probe, so mpv can discover extension functions.
#[link(name = "EGL")]
unsafe extern "C" {
    fn eglGetProcAddress(name: *const std::os::raw::c_char) -> *mut c_void;
}

fn get_proc_address(_context: &GLContext, name: &str) -> *mut c_void {
    let name = CString::new(name).expect("GL function name");
    unsafe { eglGetProcAddress(name.as_ptr()) }
}

enum EventCallback {
    Render,
    Events,
}

#[derive(Properties)]
#[properties(wrapper_type = super::Video)]
pub struct Video {
    mpv: RefCell<Mpv>,
    render_context: RefCell<Option<RenderContext>>,
    hdr: Cell<bool>,
    desired_hdr: Cell<bool>,
    switching: Cell<bool>,
    output_ready: Cell<bool>,
    diagnostic_frames: Cell<u32>,
    render_count: Cell<u64>,
    render_micros: Cell<u64>,
    render_max_micros: Cell<u64>,
}

impl Default for Video {
    fn default() -> Self {
        let log = env::var("RUST_LOG");
        let msg_level = match log {
            Ok(scope) => &format!("all={}", scope.as_str()),
            _ => "all=no",
        };

        // Required for libmpv to work alongside GTK
        gettextrs::setlocale(gettextrs::LocaleCategory::LcNumeric, "C")
            .expect("Failed to set LC_NUMERIC to C");

        let mpv = Mpv::with_initializer(|init| {
            init.set_property("config", "no")?;
            init.set_property("load-scripts", "no")?;
            init.set_property("ytdl", "no")?;
            init.set_property("hwdec", "nvdec")?;
            init.set_property("fbo-format", "rgba32f")?;
            init.set_property("dither-depth", "no")?;
            // Sigmoid scaling raises PQ black on this driver; retain linear scaling.
            init.set_property("sigmoid-upscaling", "no")?;
            init.set_property("target-prim", "bt.709")?;
            init.set_property("target-trc", "srgb")?;
            init.set_property("target-peak", "203")?;
            init.set_property("vo", "libmpv")?;
            init.set_property("video-timing-offset", "0")?;
            init.set_property("video-sync", "audio")?;
            init.set_property("terminal", "yes")?;
            init.set_property("msg-level", msg_level)?;
            Ok(())
        })
        .expect("Failed to create mpv");

        mpv.disable_deprecated_events().ok();

        Self {
            mpv: RefCell::new(mpv),
            render_context: Default::default(),
            hdr: Cell::new(false),
            desired_hdr: Cell::new(false),
            switching: Cell::new(false),
            output_ready: Cell::new(true),
            diagnostic_frames: Cell::new(0),
            render_count: Cell::new(0),
            render_micros: Cell::new(0),
            render_max_micros: Cell::new(0),
        }
    }
}

// Match the private GTK patch's C object-data flags, rather than Rust boxed
// qdata (whose pointer is non-null even when the boxed boolean is false).
fn color_flag(object: &impl IsA<glib::Object>, key: &CStr, enabled: bool) {
    unsafe {
        glib::gobject_ffi::g_object_set_data(
            object.as_ref().as_ptr(), key.as_ptr(),
            if enabled { 1usize as *mut c_void } else { std::ptr::null_mut() },
        );
    }
}

async fn switch_output(hdr: bool) -> Result<(), glib::Error> {
    let process = gtk::gio::Subprocess::newv(
        &[OsStr::new("@hdr-output@"), OsStr::new(if hdr { "hdr" } else { "sdr" })],
        gtk::gio::SubprocessFlags::NONE,
    )?;
    process.wait_check_future().await
}

impl Video {
    fn apply_color(&self, hdr: bool) {
        self.set_property("target-prim", if hdr { "bt.2020" } else { "bt.709" });
        self.set_property("target-trc", if hdr { "pq" } else { "srgb" });
        self.set_property("target-peak", if hdr { "1000" } else { "203" });
        let object = self.obj();
        color_flag(&*object, c"htpc-pq-content", hdr);
        if let Some(surface) = object.native().and_then(|native| native.surface()) {
            color_flag(&surface, c"htpc-output-pq", hdr);
        }
        self.hdr.set(hdr);
        self.diagnostic_frames.set(0);
        object.queue_render();
        object.queue_draw();
        info!("HTPC_COLOR {}", if hdr { "HDR10/PQ" } else { "SDR/sRGB" });
    }

    fn select_output(&self, hdr: bool) {
        self.desired_hdr.set(hdr);
        if self.switching.get() || (self.hdr.get() == hdr && self.output_ready.get()) {
            return;
        }
        self.switching.set(true);
        self.output_ready.set(false);
        self.obj().queue_render();
        let weak = self.obj().downgrade();
        // One worker serializes all transitions. A late HDR result cannot
        // override a newer stop/SDR request; the latest desired state wins.
        spawn_local!(async move {
            while let Some(object) = weak.upgrade() {
                let video = object.imp();
                let requested = video.desired_hdr.get();
                let mut selected = requested;
                let result = match switch_output(requested).await {
                    Ok(()) => Ok(()),
                    Err(error) if requested => {
                        error!("HDR switch failed; falling back to SDR: {error}");
                        selected = false;
                        switch_output(false).await
                    }
                    Err(error) => Err(error),
                };
                match result {
                    Ok(()) => {
                        video.apply_color(selected);
                        video.output_ready.set(true);
                    }
                    Err(error) => {
                        error!("Output switch failed; holding video black: {error}");
                        video.output_ready.set(false);
                    }
                }
                if video.desired_hdr.get() == requested {
                    video.switching.set(false);
                    object.queue_render();
                    break;
                }
            }
        });
    }

    fn select_source_output(&self) {
        let mpv = self.mpv.borrow();
        let gamma = mpv.get_property::<String>("video-params/gamma").unwrap_or_default();
        info!("HTPC_SOURCE gamma={} hwdec={} dimensions={}x{}", gamma,
            mpv.get_property::<String>("hwdec-current").unwrap_or_default(),
            mpv.get_property::<i64>("width").unwrap_or_default(),
            mpv.get_property::<i64>("height").unwrap_or_default());
        // PQ/HDR10 is the validated path. HLG stays in SDR with mpv tone mapping.
        self.select_output(gamma == "pq");
    }
    fn on_event<T: Fn(Event)>(&self, callback: T) {
        while let Some(result) = self.mpv.borrow().wait_event(0.0) {
            match result {
                Ok(event) => callback(event),
                Err(Error::Raw(e)) => {
                    self.select_output(false);
                    error!("MPV errored with: {e}");
                    self.obj()
                        .emit_by_name::<()>("playback-ended", &[&"error".to_string()]);
                }
                Err(e) => error!("Failed to wait for event: {e}"),
            }
        }
    }

    fn unobserve_properties(&self) {
        if let Err(e) = self.mpv.borrow().unobserve_property(0) {
            error!("Failed to unobserve properties: {e}");
        }
    }

    pub fn send_command(&self, name: &str, args: &[&str]) {
        if let Err(e) = self.mpv.borrow().command(name, args) {
            error!("Failed to send command {name}: {e}");
        }
    }

    pub fn observe_property(&self, name: &str, format: Format) {
        if let Err(e) = self.mpv.borrow().observe_property(name, format, 0) {
            error!("Failed to observe property {name}: {e}");
        }
    }

    pub fn set_property<T: SetData>(&self, name: &str, value: T) {
        if let Err(e) = self.mpv.borrow().set_property(name, value) {
            error!("Failed to set property {name}: {e}");
        }
    }
}

#[glib::object_subclass]
impl ObjectSubclass for Video {
    const NAME: &'static str = "Video";
    type Type = super::Video;
    type ParentType = gtk::GLArea;
}

#[glib::derived_properties]
impl ObjectImpl for Video {
    fn constructed(&self) {
        self.parent_constructed();
        color_flag(&*self.obj(), c"htpc-float-content", true);
        self.obj().set_allowed_apis(gtk::gdk::GLAPI::GL);
        self.obj().set_required_version(3, 2);
        self.obj().set_auto_render(false);
        let weak = self.obj().downgrade();
        glib::timeout_add_local(Duration::from_secs(5), move || {
            let Some(object) = weak.upgrade() else { return glib::ControlFlow::Break; };
            let video = object.imp();
            let count = video.render_count.replace(0);
            let micros = video.render_micros.replace(0);
            let maximum = video.render_max_micros.replace(0);
            if count > 0 {
                let mpv = video.mpv.borrow();
                info!("HTPC_PERF frames={} render_avg_us={} render_max_us={} dropped={} decoder_dropped={} avsync={} hwdec={} cache_pause={} fps={} cache_bytes={}",
                    count, micros / count, maximum,
                    mpv.get_property::<i64>("frame-drop-count").unwrap_or(-1),
                    mpv.get_property::<i64>("decoder-frame-drop-count").unwrap_or(-1),
                    mpv.get_property::<f64>("avsync").unwrap_or_default(),
                    mpv.get_property::<String>("hwdec-current").unwrap_or_default(),
                    mpv.get_property::<bool>("paused-for-cache").unwrap_or_default(),
                    mpv.get_property::<f64>("container-fps").unwrap_or_default(),
                    mpv.get_property::<i64>("demuxer-cache-state/fw-bytes").unwrap_or(-1));
            }
            glib::ControlFlow::Continue
        });
    }

    fn signals() -> &'static [Signal] {
        static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
        SIGNALS.get_or_init(|| {
            vec![
                Signal::builder("property-changed")
                    .param_types([str::static_type(), Variant::static_type()])
                    .build(),
                Signal::builder("playback-started").build(),
                Signal::builder("playback-ended")
                    .param_types([str::static_type()])
                    .build(),
            ]
        })
    }
}

impl WidgetImpl for Video {
    fn realize(&self) {
        self.parent_realize();

        let object = self.obj();
        object.make_current();
        if object.error().is_some() {
            return;
        }
        unsafe {
            let version = epoxy::GetString(epoxy::VERSION);
            if !version.is_null() {
                info!("HTPC_GL {}", CStr::from_ptr(version.cast()).to_string_lossy());
            }
        }

        if let Some(context) = object.context() {
            let mut mpv = self.mpv.borrow_mut();
            // Use a distinct observer ID: the web UI clears its ID 0 at EOF.
            mpv.observe_property("video-params/gamma", Format::String, 1).ok();
            let (sender, receiver) = flume::unbounded::<EventCallback>();

            spawn_local!(clone!(
                #[weak(rename_to = video)]
                self,
                #[weak]
                object,
                async move {
                    while let Ok(event) = receiver.recv_async().await {
                        match event {
                            EventCallback::Render => {
                                object.queue_render();
                            }
                            EventCallback::Events => {
                                video.on_event(|event| match event {
                                    Event::StartFile => {
                                        object.emit_by_name::<()>("playback-started", &[]);
                                    }
                                    Event::FileLoaded => video.select_source_output(),
                                    Event::PropertyChange { name, change, .. } => {
                                        if name == "video-params/gamma" {
                                            video.select_source_output();
                                        }
                                        let value = match change {
                                            PropertyData::Str(v) => Some(v.to_variant()),
                                            PropertyData::Flag(v) => Some(v.to_variant()),
                                            PropertyData::Double(v) => Some(v.to_variant()),
                                            _ => None,
                                        };

                                        if let Some(value) = value {
                                            object.emit_by_name::<()>(
                                                "property-changed",
                                                &[&name, &value],
                                            );
                                        }
                                    }
                                    Event::EndFile(reason) => {
                                        video.select_output(false);
                                        let reason = match reason {
                                            mpv_end_file_reason::Eof => "eof".to_string(),
                                            mpv_end_file_reason::Stop => "stop".to_string(),
                                            mpv_end_file_reason::Redirect => "redirect".to_string(),
                                            mpv_end_file_reason::Error => "error".to_string(),
                                            mpv_end_file_reason::Quit => "quit".to_string(),
                                            _ => "other".to_string(),
                                        };

                                        object.emit_by_name::<()>("playback-ended", &[&reason]);
                                        video.unobserve_properties();
                                    }
                                    _ => {}
                                });
                            }
                        }
                    }
                }
            ));

            let wakeup_sender = sender.clone();
            mpv.set_wakeup_callback(move || {
                wakeup_sender.send(EventCallback::Events).ok();
            });

            let mut render_params = vec![
                RenderParam::ApiType(RenderParamApiType::OpenGl),
                RenderParam::InitParams(OpenGLInitParams {
                    get_proc_address,
                    ctx: context,
                }),
            ];

            let display = object.display();
            if let Ok(display) = display.downcast::<WaylandDisplay>()
                && let Some(display) = display.wl_display()
            {
                render_params.push(RenderParam::WaylandDisplay(
                    display.id().as_ptr() as *const c_void
                ));
            }

            let mpv_handle = unsafe { mpv.ctx.as_mut() };
            let mut render_context = RenderContext::new(mpv_handle, render_params)
                .expect("Failed to create render context");

            let render_sender = sender.clone();
            render_context.set_update_callback(move || {
                render_sender.send(EventCallback::Render).ok();
            });

            *self.render_context.borrow_mut() = Some(render_context);
        }
    }

    fn unrealize(&self) {
        self.select_output(false);
        self.obj().make_current();
        if let Some(render_context) = self.render_context.borrow_mut().take() {
            drop(render_context);
        }

        self.parent_unrealize();
    }
}

impl GLAreaImpl for Video {
    fn render(&self, _context: &GLContext) -> Propagation {
        let object = self.obj();

        let mut fbo = 0;
        unsafe {
            epoxy::GetIntegerv(epoxy::FRAMEBUFFER_BINDING, &mut fbo);
        }

        let scale_factor = object.scale_factor();
        let width = object.width() * scale_factor;
        let height = object.height() * scale_factor;

        if self.switching.get() || !self.output_ready.get() || width == 0 || height == 0 {
            unsafe {
                epoxy::ClearColor(0.0, 0.0, 0.0, 1.0);
                epoxy::Clear(epoxy::COLOR_BUFFER_BIT);
            }
            return Propagation::Stop;
        }

        let render_start = Instant::now();
        if let Some(ref render_context) = *self.render_context.borrow() {
            render_context
                .render_with_format::<GLContext>(fbo, width, height, true, epoxy::RGBA16F as i32)
                .expect("Failed to render");
        }

        let micros = render_start.elapsed().as_micros() as u64;
        self.render_count.set(self.render_count.get() + 1);
        self.render_micros.set(self.render_micros.get() + micros);
        self.render_max_micros.set(self.render_max_micros.get().max(micros));
        let frames = self.diagnostic_frames.get() + 1;
        self.diagnostic_frames.set(frames);
        if frames == 30 && env::var_os("HTPC_HDR_DIAGNOSTICS").is_some() {
            unsafe {
                epoxy::BindFramebuffer(epoxy::FRAMEBUFFER, fbo as u32);
                let mut bits = 0;
                epoxy::GetFramebufferAttachmentParameteriv(epoxy::FRAMEBUFFER,
                    epoxy::COLOR_ATTACHMENT0, epoxy::FRAMEBUFFER_ATTACHMENT_RED_SIZE, &mut bits);
                let mut samples = Vec::new();
                for index in 0..8 {
                    let mut pixel = [0f32; 4];
                    epoxy::ReadPixels((2 * index + 1) * width / 16, height / 2,
                        1, 1, epoxy::RGBA, epoxy::FLOAT, pixel.as_mut_ptr().cast());
                    samples.push(pixel[0]);
                }
                info!("HTPC_FBO bits={} hdr={} dimensions={}x{} samples={:?} error={}",
                    bits, self.hdr.get(), width, height, samples, epoxy::GetError());
            }
        }
        Propagation::Stop
    }
}
