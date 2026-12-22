//! 进程入口与消息分派：`run`、窗口过程、托盘/设置动作、IPC 转交、退出与诊断。
//!
//! 这里是"所有事情的入口"，所以只做**分派**——真正的动作都在别的模块里。

use super::*;

/// 程序入口（一次性预览模式）。返回进程退出码。
///
/// 改造后不再常驻：没有全局键盘钩子、没有托盘、没有单实例锁/转发、没有开机自启/自动更新，
/// 也不等待"下次按键"。流程只有一条：
///   解析参数 → 校验文件与渲染器 → 建窗口 → 调用原有 `show_preview` → 消息泵直到窗口关闭 → 退出。
///
/// 日志固定追加到 `%TEMP%\\FilePreview.log`（GUI 子系统没有 stdout/stderr），
/// 记录启动参数、选中的渲染器、错误原因与退出码。
pub fn run() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let started = Instant::now();

    // 先读现有配置（决定日志级别 / 置顶 / 后端偏好 / 渲染参数），但日志文件固定写 TEMP。
    let (mut config, config_err) = Config::load(&paths::config_path());
    let level = Level::from_env_or(level_from_str(&config.log_level));
    let log_path = std::env::temp_dir().join("FilePreview.log");
    let _ = log::init(level, &log_path);

    log_info!(SCOPE, "=== 启动 {}（一次性预览模式）===", version::banner());
    log_info!(SCOPE, "启动参数: {:?}", args);
    log_info!(SCOPE, "日志文件: {:?}", log_path);
    if let Some(err) = config_err {
        log_warn!(SCOPE, "配置读取提示：{err}");
    }

    // ---- 命令行：只接受单个文件路径 + 可选 --pin / --top ----
    let (path, pin, top) = match cli::parse(args) {
        Command::Help => {
            // 终端可见时直接打到父控制台；无控制台时仍写日志兜底。
            qlr_platform::console::write_line(cli::usage());
            log_info!(SCOPE, "帮助：\n{}", cli::usage());
            return finish(0, "显示帮助", started);
        }
        Command::Version => {
            qlr_platform::console::write_line(&version::banner());
            log_info!(SCOPE, "{}", version::banner());
            return finish(0, "显示版本", started);
        }
        Command::Invalid(reason) => {
            log_error!(SCOPE, "参数错误：{reason}");
            log_error!(SCOPE, "用法：\n{}", cli::usage());
            return finish(2, &format!("参数错误：{reason}"), started);
        }
        Command::Preview { path, pin, top } => (path, pin, top),
    };

    let target = PathBuf::from(&path);
    let meta = match std::fs::metadata(&target) {
        Ok(m) => m,
        Err(e) => {
            log_error!(SCOPE, "文件不存在或无法访问：{path}（{e}）");
            return finish(3, "文件不存在或无法访问", started);
        }
    };

    // ---- 基础环境（与原版一致的部分）----
    dpi::enable_per_monitor_v2();
    dpi::seed_thread(dpi::system_dpi());
    window::install_dpi_hook();
    crash::install_hook();
    crash::report_previous_crash();

    backend::apply_config(&config);
    dpi::set_content_percent(config.content_scale_percent);
    let kind = format::kind_for_path(&target);
    let Some(backend) = backend::resolve(&target, kind) else {
        log_error!(SCOPE, "不支持的格式：{path}（kind={kind}）");
        return finish(4, "不支持的格式", started);
    };
    let plugin_name = if backend.id() == "plugin" {
        plugins::host()
            .find_for_path(&target)
            .map(|p| p.name().to_string())
    } else {
        None
    };
    if top {
        config.topmost = true;
    }
    log_info!(
        SCOPE,
        "选择的渲染器: backend={} kind={} plugin={} is_dir={} topmost={} pin={}",
        backend.id(),
        kind,
        plugin_name.as_deref().unwrap_or("-"),
        meta.is_dir(),
        config.topmost,
        pin
    );
    log_info!(SCOPE, "config: {}", config.summary());

    ONE_SHOT.store(true, Ordering::Relaxed);

    // Shell 选中项 / 系统预览处理器要 COM（STA）；仍在 UI 线程初始化。
    let com_ok = selection::init_com();
    log_info!(
        SCOPE,
        "COM 初始化={com_ok} 令牌完整性={}",
        integrity::describe()
    );

    // 注册窗口类（一次性宿主 + 预览；宿主只作内部消息窗口，不再是对外 IPC 入口）。
    const SHOT_HOST_CLASS: &str = "FilePreview.OneShotHost";
    for class in [SHOT_HOST_CLASS, PREVIEW_CLASS] {
        if let Err(e) = window::register_class(class, Some(wndproc)) {
            log_error!(
                SCOPE,
                "注册窗口类 {class} 失败：{}",
                qlr_platform::to_core(e)
            );
            return finish(5, "注册窗口类失败", started);
        }
    }
    let host = match window::create_host_window(SHOT_HOST_CLASS, &version::banner()) {
        Ok(h) => h,
        Err(e) => {
            log_error!(SCOPE, "创建宿主窗口失败：{}", qlr_platform::to_core(e));
            return finish(5, "创建宿主窗口失败", started);
        }
    };
    let preview = match window::create_preview_window(PREVIEW_CLASS, "FilePreview 预览") {
        Ok(h) => h,
        Err(e) => {
            log_error!(SCOPE, "创建预览窗口失败：{}", qlr_platform::to_core(e));
            return finish(5, "创建预览窗口失败", started);
        }
    };
    // 悬停缩略图与卡片自渲染（与原版一致，只为预览服务）。
    qlr_platform::thumbnail::attach_window(preview);
    qlr_platform::thumbnail::set_card_shot(super::cardshot::card_shot);
    let _effects = win11::apply(preview);

    // 会话状态 + 驱动窗。注意这里**没有**：
    //  - 单实例互斥体 / FindWindow 转发 / WM_COPYDATA（wndproc 在一次性模式下忽略 IPC 消息）
    //  - 托盘图标与菜单（无 tray::add）
    //  - 全局键盘/鼠标钩子（不调用 hotkey::start）
    //  - 开机自启同步、自动更新检查
    //  - 跟随选中项线程、投机预渲染线程
    let _session = new_session(preview, host, config, started);
    set_driver(Some(preview.0 as isize));
    let _ = RESULT.set(Mutex::new(Vec::new()));

    // 渲染线程：预览必需，保留。
    match spawn_render_worker(host) {
        Ok((tx, epoch)) => {
            let _ = JOB_TX.set(Mutex::new(tx));
            RENDER_EPOCH.store(epoch, Ordering::Release);
        }
        Err(e) => log_error!(SCOPE, "渲染线程启动失败（只能出占位文字）：{e}"),
    }
    // 页渲染线程（原"预渲染线程"）：必须保留——PDF 多页连续滚动时
    // `request_flow_page` 靠它把当前视口外的页异步渲染进页缓存（见 render.rs）。
    // 一次性模式下只有该按需路径会用到它，不做"按资源管理器选中项投机预热"。
    match spawn_prewarm_worker() {
        Ok(()) => log_info!(SCOPE, "页渲染线程就绪（PDF 多页滚动按需补页）"),
        Err(e) => log_warn!(SCOPE, "页渲染线程启动失败（PDF 只能看当前页）：{e}"),
    }

    // 插件列表（插件渲染器按需取用）。
    let host_plugins = plugins::host();
    log_info!(
        SCOPE,
        "插件就绪 dir={} loaded={} extensions={} errors={}",
        host_plugins.dir().display(),
        host_plugins.plugins().len(),
        host_plugins.extension_count(),
        host_plugins.errors().len()
    );
    for error in host_plugins.errors() {
        log_warn!(SCOPE, "插件加载失败 {error}");
    }

    // 只起与本次预览相关的计时器：
    //  - TIMER_FOLLOW 在一次性模式下只做缓存/旧处理器清理（on_follow_timer 头部短路，不跟随选中项、不预热）；
    //  - TIMER_WATCHDOG 渲染看门狗；TIMER_RELOAD 自动重载（配置开启时）；TIMER_CHROME 顶栏悬停。
    // 不再起 TIMER_SHEET_KEYS（它每 25ms GetAsyncKeyState 轮询 Ctrl+C，属于全局键盘监听）。
    window::start_timer(preview, TIMER_FOLLOW, FOLLOW_INTERVAL_MS);
    window::start_timer(preview, TIMER_WATCHDOG, WATCHDOG_INTERVAL_MS);
    window::start_timer(preview, TIMER_RELOAD, RELOAD_POLL_MS);
    window::start_timer(preview, TIMER_CHROME, CHROME_HOVER_MS);

    log_info!(
        SCOPE,
        "壳层就绪 window_created={}ms（一次性模式：无热键/托盘/单实例/自动更新）",
        started.elapsed().as_millis()
    );

    // ---- 直接复用原有"显示某个文件"的核心入口 ----
    show_preview(Some(target.clone()));
    if pin {
        // 映射到项目现有「阻止关闭」（pinned）：Esc/空格不会误关，顶栏 × 仍可关闭。
        with_state(|s| s.pinned = true);
    }
    if !with_state(|s| s.visible).unwrap_or(false) {
        log_error!(SCOPE, "预览未能显示：{path}");
        return finish(6, "预览未能显示", started);
    }
    // 没有全局键盘钩子后，预览窗需要被点击激活才能收到 Esc 等按键；这里解除 NOACTIVATE。
    // 系统预览处理器（Office）自己决定激活策略（PPT 接管输入时保持不可激活），不覆盖。
    if backend.id() != "shell" {
        window::set_activatable(preview, true);
    }
    log_info!(SCOPE, "PREVIEW 已显示 {path}（等待窗口关闭）");

    // ---- 等待窗口关闭：close_window/hide_preview 在一次性模式下会投递 WM_QUIT ----
    let mut exit_reason = "窗口关闭";
    loop {
        match window::pump() {
            window::Pump::Message(msg) => window::dispatch(&msg),
            window::Pump::Quit => {
                log_info!(SCOPE, "消息泵收到 WM_QUIT");
                break;
            }
            window::Pump::Error => {
                log_error!(SCOPE, "消息泵 GetMessageW 返回错误");
                exit_reason = "消息泵错误";
                break;
            }
        }
    }

    // 清理：先兜底停媒体（hide_preview 正常已停过，这里防系统直接 WM_QUIT 的路径），
    // 再装退出看门狗，防止第三方 DLL 的 DllMain 卡住进程退出。
    if with_state(|s| s.visible).unwrap_or(false) {
        hide_preview();
    }
    stop_audio();
    stop_video();
    arm_exit_watchdog(Duration::from_secs(5));
    if com_ok {
        selection::uninit_com();
    }
    finish(0, exit_reason, started)
}

/// 统一出口：写"退出码 + 原因 + 总耗时"日志后返回退出码。
fn finish(code: u8, reason: &str, started: Instant) -> ExitCode {
    if code == 0 {
        log_info!(
            SCOPE,
            "退出码={code} 原因={reason} 总运行 {}ms",
            started.elapsed().as_millis()
        );
    } else {
        // 从终端启动时把错误原因一并输出到父控制台（同样写入日志兜底）。
        let log_hint = log::path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "FilePreview.log".to_string());
        qlr_platform::console::write_line(&format!(
            "FilePreview: {reason}（退出码 {code}，日志：{log_hint}）"
        ));
        log_error!(
            SCOPE,
            "退出码={code} 原因={reason} 总运行 {}ms",
            started.elapsed().as_millis()
        );
    }
    ExitCode::from(code)
}

/// 退出看门狗：清理阶段卡住就强制结束进程（调用点见 `run()`）。
///
/// 为什么需要它：`quit()` 只负责把消息泵停掉，之后还要摘热键钩子、卸托盘、
/// 反初始化 COM。这几步都会进第三方代码（钩子线程、插件 DLL 的 DllMain），
/// 一旦对方卡住，进程就永远停在"没有窗口、任务管理器里还在"的状态——用户唯一的
/// 出路是手动结束进程。这里给清理一个硬上限，到点自己走 `TerminateProcess`：
/// 不触发 DLL detach 流程（卡住我们的正是它），也不等任何线程收尾。
pub(crate) fn arm_exit_watchdog(limit: Duration) {
    let spawned = std::thread::Builder::new()
        .name("filepreview-exit-watchdog".into())
        .spawn(move || {
            std::thread::sleep(limit);
            log_error!(
                SCOPE,
                "退出清理超过 {}s 仍未结束（第三方 DLL/钩子线程卡住），强制结束进程",
                limit.as_secs()
            );
            window::terminate_self(1);
            // TerminateProcess 正常情况下当场生效；万一被拒（受保护句柄），
            // 再用 std 的保底退出，至少不会把控制权交给卡住的清理代码。
            std::process::exit(1);
        });
    if spawned.is_err() {
        log_error!(
            SCOPE,
            "退出看门狗线程起不来（内存不足？），清理阶段没有超时保护"
        );
    }
}

pub(crate) fn level_from_str(s: &str) -> Level {
    match s {
        "error" => Level::Error,
        "warn" => Level::Warn,
        "debug" => Level::Debug,
        "trace" => Level::Trace,
        _ => Level::Info,
    }
}

// ---------------------------------------------------------------------------
// 渲染线程（M2）
// ---------------------------------------------------------------------------

/// 把请求转交给已在运行的实例。
pub(crate) fn forward(host: HWND, request: &Request, started: Instant) -> ExitCode {
    match instance::send_request(host, &request.to_bytes()) {
        Ok(()) => {
            log_info!(
                SCOPE,
                "请求已转交：action={:?} path={:?}，耗时 {}ms",
                request.action,
                request.path,
                started.elapsed().as_millis()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            log_error!(SCOPE, "转交请求失败：{}", qlr_platform::to_core(e));
            ExitCode::from(3)
        }
    }
}

///
/// 每次请求进来先 `begin_request()`：SHOW/HIDE 报的延迟是"这一步花了多久"，
/// 而不是"进程活了多久"。`on_hotkey` 走的是另一条入口（真实空格），那里也要调一次，
/// 否则从托盘/热键进来的预览会报出几十秒的假延迟。
pub(crate) fn begin_request() {
    with_state(|s| s.request_started = Instant::now());
}

pub(crate) fn apply_request(request: &Request) {
    log_debug!(
        SCOPE,
        "收到请求 action={:?} path={:?}",
        request.action,
        request.path
    );
    begin_request();
    match request.action {
        Action::Toggle => toggle(request.path.as_deref().map(PathBuf::from)),
        Action::Show => show_preview(request.path.as_deref().map(PathBuf::from)),
        Action::Hide => {
            hide_preview();
        }
        Action::Quit => quit(),
        Action::Ping => log_debug!(SCOPE, "收到 Ping"),
        // 模拟热键：和真实钩子走同一个处理函数，延迟按 0 记（没有经过钩子）。
        // 键码取配置里"打开/关闭预览"的绑定，改键后冒烟测试仍能对准。
        Action::HotkeyProbe => {
            let vk = with_state(|s| {
                s.config
                    .hotkeys
                    .binding(qlr_core::keymap::Action::Toggle)
                    .vk
            })
            .unwrap_or(0x20);
            on_hotkey(vk as usize, window::now_ms())
        }
        Action::Settings => open_settings(),
        Action::Pin => pin_current(),
        Action::PageNext => turn_page(1),
        Action::PagePrev => turn_page(-1),
        Action::ZoomIn => set_zoom(1.25),
        Action::ZoomOut => set_zoom(0.8),
        Action::ZoomReset => zoom_reset(),
        Action::Pan { dx, dy } => pan_by(dx, dy),
        Action::Wheel { delta } => on_wheel(delta),
        // 只给自动化用：钩子会过滤合成按键，脚本按不出真的方向键。
        Action::Scroll { delta } => {
            scroll_text_by(delta as isize);
        }
    }
}

pub(crate) fn toggle(path: Option<PathBuf>) {
    let (visible, last) = with_state(|s| (s.visible, s.last_path.clone())).unwrap_or((false, None));
    // Toggle 的语义（对齐 QuickLook 的空格键行为）：
    // - 带路径的调用 = "我要看这个文件"：同一个文件再按一次才收起，换了文件就直接换成新的；
    // - 不带路径 = 纯开/关。
    // 1.0.10：开了"阻止关闭"之后，空格不能再把它收起来（换成别的文件仍然允许）。
    match path {
        Some(new_path) => {
            // 带路径的语义（CLI/自动化/选中项变化）：同文件=收起，换文件=直接切换。
            // 注意：空格热键在 `input.rs::on_hotkey_toggle` 里先判 visible 走"收起"，
            // 所以"预览图片按空格跳到视频"不会再发生；这里保留切换语义给显式打开。
            if visible {
                if last.as_deref() == Some(new_path.as_path()) {
                    if close_blocked("空格") {
                        return;
                    }
                    hide_preview();
                } else {
                    show_preview(Some(new_path));
                }
            } else {
                show_preview(Some(new_path));
            }
        }
        None => {
            // 不带路径 = 纯开关，但**只允许"收起"**。
            //
            // 用户实测反馈："打开程序的时候，只应该出现在后台，前台不要留窗口"。
            // 早期版本在裸启动时弹一个空窗口（还会把上次的内容重新翻出来），
            // 双击一下就被窗口占住前台 —— 所以没有路径时一律不新建窗口。
            // 想看说明/占位内容请用托盘菜单或 `--show`，那是显式意图。
            if visible {
                if close_blocked("空格") {
                    return;
                }
                hide_preview();
            } else {
                log_debug!(SCOPE, "裸 Toggle 且窗口未显示：忽略（保持后台）");
            }
        }
    }
}

/// "阻止关闭"开着时拒绝收起窗口，返回 `true` 表示这次收起被挡下了。
///
/// 只挡**含糊意图**（空格、Esc 这类"顺手关掉"）；顶栏的 × 和托盘退出是显式点击，
/// 照样能关——否则用户开了锁就再也关不掉，只能杀进程。
pub(crate) fn close_blocked(how: &str) -> bool {
    let pinned = with_state(|s| s.pinned && s.visible).unwrap_or(false);
    if pinned {
        log_info!(SCOPE, "已开启「阻止关闭」，忽略{how}");
        window::beep();
    }
    pinned
}

pub(crate) fn quit() {
    log_info!(SCOPE, "收到退出请求");
    if ONE_SHOT.load(Ordering::Relaxed) {
        // 一次性模式：退出即进程结束。兜底把浮层/音视频设备都收干净（hide_preview 正常已做过）。
        if let Some(hwnd) = preview_raw() {
            qlr_platform::image_layer::hide(hwnd);
            super::chrome::forget_gpu_chrome(hwnd);
        }
        super::video_strip::hide();
        stop_audio();
        stop_video();
    }
    // 位置记忆（1.0.13）：托盘退出时窗口可能还开着，退出前补一次落盘。
    persist_position();
    window::post_quit();
}

pub(crate) fn pending_requests() -> &'static Mutex<Vec<Request>> {
    PENDING.get_or_init(|| Mutex::new(Vec::new()))
}
/// 处理排队的请求（从消息循环里调用，此时已不在输入同步呼叫里）。
pub(crate) fn drain_pending() {
    loop {
        let next = pending_requests().lock().ok().and_then(|mut q| {
            if q.is_empty() {
                None
            } else {
                Some(q.remove(0))
            }
        });
        match next {
            Some(request) => apply_request(&request),
            None => return,
        }
    }
}

pub(crate) fn on_tray(lparam: LPARAM) {
    // 低 16 位是鼠标消息，高 16 位是图标 id（这里只有一个图标，忽略 id）。
    let mouse_message = (lparam.0 as u32) & 0xFFFF;
    // 双击托盘图标：可见→收起；未显示→什么都不做。
    // 不能调 show_preview(None)：它的 `path.or(last)` 会把上一次（已关闭）的视频重新弹出来。
    // （1.15.13 回归，用户 12-18 反馈"双击任务栏会跳已关闭的视频窗口"。）
    if mouse_message == WM_LBUTTONDBLCLK {
        if with_state(|s| s.visible).unwrap_or(false) {
            hide_preview();
        } else {
            toggle(None);
        }
        return;
    }
    if mouse_message != WM_RBUTTONUP {
        return;
    }
    let Some(host) = with_state(|s| s.host) else {
        return;
    };
    match tray::show_menu(host.raw()) {
        tray::menu::SETTINGS => open_settings(),
        tray::menu::EXIT => quit(),
        tray::menu::CHECK_UPDATE => {
            if let Some((h, c)) = with_state(|s| (s.host, s.config.clone())) {
                super::update::check_or_open(h.raw(), c);
            }
        }
        _ => {}
    }
}

/// 打开设置窗口（托盘菜单 + `--settings` 共用）。
pub(crate) fn open_settings() {
    let Some((host, config)) = with_state(|s| (s.host, s.config.clone())) else {
        return;
    };
    settings::open(host.raw(), &config);
    log_info!(SCOPE, "设置窗口：已请求打开");
}

/// 设置窗保存完毕：重读配置 → 热更新钩子绑定。
///
/// 为什么不直接让设置窗改钩子：钩子的绑定表是平台层的**进程级全局量**，
/// 而"谁读配置"应该只有一处。设置窗写文件、宿主读文件，两边职责不交叉。
pub(crate) fn on_settings_saved() {
    let path = paths::config_path();
    let (config, err) = Config::load(&path);
    if let Some(e) = err {
        log_warn!(SCOPE, "设置保存后重读配置有问题：{e}");
    }
    hotkey::set_bindings(config.hotkeys.packed());
    with_state(|s| s.config = config.clone());
    // 顶栏「窗口置顶」开关立即生效（1.15.13）：此后只认 config.topmost 这个唯一真源。
    // 视频始终置顶（libmpv 自绘子窗口的既有行为），不受这个开关影响。
    if let Some(h) = with_state(|s| s.host) {
        let video = with_state(|s| s.video.is_some() || s.mpv.is_some()).unwrap_or(false);
        window::set_topmost(h.raw(), config.topmost || video);
    }
    // 后端偏好热更新：设置里刚改的「内置/保真」下一次预览就生效。
    backend::apply_config(&config);
    log_info!(SCOPE, "配置已热更新：{}", config.summary());
}

/// 把"打开外部程序后被打掉的置顶"补回来（1.15.17）。
///
/// 判据只看 `config.topmost`（+ 视频强制置顶），不看窗口此刻的样式：用户反馈的现象
/// 就是"外部程序上来之后置顶没了"，这时候 `is_topmost` 已经是 `false`——拿它当条件
/// 等于在最该修的时刻跳过。日志里把"补之前确实丢了"单独记一条 `log_info!`，用户的机器
/// 上如果还复现，看日志就能一眼分辨是"又被清掉了"还是"根本没进这条路径"。
fn retopmost_after_open(hwnd: HWND, stage: &str) {
    let wanted =
        with_state(|s| s.config.topmost || s.video.is_some() || s.mpv.is_some()).unwrap_or(false);
    if !wanted {
        return;
    }
    if window::is_topmost(hwnd) {
        // 还顶着：外部窗只是抢了前台，再压一次就够，不必打扰日志默认级别。
        window::set_topmost(hwnd, true);
        log_debug!(SCOPE, "在其他应用打开后重新置顶（{stage}）");
    } else {
        window::set_topmost(hwnd, true);
        log_info!(SCOPE, "置顶被外部程序清除，已在 {stage} 后补回");
    }
}

/// 窗口过程入口：先进入"本窗口"的会话上下文（对比模式多窗口的关键），再跑真正的过程体。
/// 用守卫包裹，`ShowWindow` 等同步派发的重入消息能正确恢复上一层 CURRENT。
pub(crate) unsafe extern "system" fn wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let _session_guard = enter_session(hwnd.0 as isize);
    unsafe { wndproc_body(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn wndproc_body(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        // 1.8.3：每条消息先对齐到本窗口的 DPI。放在最前面有两个作用：
        // 1) 绘制前 `dpi::px()` 拿到的是本窗口 DPI（预热线程、设置窗、跨屏拖动都靠它）；
        // 2) `WM_DPICHANGED` 到达时 DPI 已经变了，`enter` 会发现变化并触发字体重建钩子。
        dpi::enter(hwnd);
        log_debug!(SCOPE, "wm=0x{msg:04X}");
        match msg {
            // 去掉系统边框/标题栏，同时保留 DWM 阴影与亚克力。
            WM_NCCALCSIZE if wparam.0 != 0 => LRESULT(0),
            // 返回 1 表示"背景我自己管"，避免擦除时把亚克力刷成实色。
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                repaint(hwnd);
                LRESULT(0)
            }
            WM_COPYDATA => {
                // 一次性模式没有"已有实例转发参数"这回事：忽略任何外部转交。
                if ONE_SHOT.load(Ordering::Relaxed) {
                    log_warn!(SCOPE, "一次性模式：忽略 WM_COPYDATA");
                    return LRESULT(0);
                }
                on_copy_data(hwnd, lparam);
                LRESULT(1)
            }
            ipc::WM_QLR_INVOKE => {
                if ONE_SHOT.load(Ordering::Relaxed) {
                    return LRESULT(0);
                }
                // 先收掉待卸的系统预览处理器（此时已经脱离了 WM_COPYDATA 的同步调用栈）。
                drain_shell_trash();
                drain_pending();
                LRESULT(0)
            }
            ipc::WM_TRAY_CALLBACK => {
                if ONE_SHOT.load(Ordering::Relaxed) {
                    return LRESULT(0);
                }
                on_tray(lparam);
                LRESULT(0)
            }
            ipc::WM_QLR_HOTKEY => {
                // 一次性模式不安装全局钩子，也不接受外部伪造的"热键"消息。
                if ONE_SHOT.load(Ordering::Relaxed) {
                    return LRESULT(0);
                }
                on_hotkey(wparam.0, lparam.0 as u32);
                LRESULT(0)
            }
            ipc::WM_QLR_ESCAPE => {
                // 对比模式：Esc 关掉"光标所在的预览窗"（含被锁窗）；光标不在任何预览窗上时
                // 退回驱动窗。
                let target = preview_under_cursor().or_else(driver);
                log_debug!(SCOPE, "ESC 关闭预览 target={:?}", target);
                if let Some(target) = target {
                    close_window(target);
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                // 1.9.4：光标在预览窗上滚轮时，Windows 也会把 WM_MOUSEWHEEL 投到这里
                // （预览窗是 NOACTIVATE，焦点一直在别处，钩子那条路不一定通）。
                // 高 16 位是带符号的增量（一格 ±120），和钩子投来的 WM_QLR_WHEEL 等价。
                let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
                log_debug!(SCOPE, "WHEEL 直投 delta={delta}");
                // 悬停卡片立刻收（1.16.x）：滚完之后行已经换了一批，卡片指的行不对了。
                super::archive::thumb_hide(hwnd);
                on_wheel(delta);
                LRESULT(0)
            }
            WM_MOUSEHWHEEL => {
                // 横向滚轮（部分鼠标/触控板）：Shift 语义交给 on_wheel 判断不了，
                // 直接按"左右滚表格"处理。
                let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
                log_debug!(SCOPE, "HWHEEL 直投 delta={delta}");
                sheet_scroll_by(-delta / 120 * 64 * 3, 0);
                LRESULT(0)
            }
            ipc::WM_QLR_WHEEL => {
                // wparam 里是 i16 的滚轮增量（一格 ±120）
                let delta = (wparam.0 as i32) as i16 as i32;
                // 走总入口：文本滚、图片/PDF 缩（1.0.1 前这里直连 wheel_zoom 是错的）。
                super::archive::thumb_hide(hwnd);
                on_wheel(delta);
                LRESULT(0)
            }
            ipc::WM_QLR_THUMB => {
                // 悬停缩略图取好了（1.16.x）：只有正在等卡片时才重画，其余情况忽略。
                super::archive::thumb_repaint_if_armed(hwnd);
                LRESULT(0)
            }
            ipc::WM_QLR_RENDER => {
                on_render_done();
                LRESULT(0)
            }
            ipc::WM_QLR_SETTINGS_SAVED => {
                on_settings_saved();
                LRESULT(0)
            }
            ipc::WM_QLR_FOLLOW => {
                // 跟随线程发现选中项变了（1.7.6）：立刻切，不等计时器。
                on_follow_wake();
                LRESULT(0)
            }
            ipc::WM_QLR_SHELLFIT => {
                // 窗口尺寸稳下来了：把系统预览处理器的内容子窗口对齐到新尺寸（1.7.9）。
                fit_shell_to_window();
                LRESULT(0)
            }
            ipc::WM_QLR_APPLY_UPDATE => {
                // 更新包已解压就绪、外部更新器已在等本进程退出（1.15.8）：
                // 在 UI 线程上走正常退出流程，更新器随后覆盖并重启。
                log_info!(SCOPE, "收到「应用更新」请求：退出以替换程序");
                quit();
                LRESULT(0)
            }
            ipc::WM_QLR_FOLDER_SCAN => {
                // 文件夹总大小统计有进展（1.15.16）：数字在扫描槽里，这里只重画底栏。
                // 120 ms 一次；别在这里做任何 IO —— UI 线程只负责上屏。
                window::invalidate(hwnd);
                LRESULT(0)
            }
            ipc::WM_QLR_PAGE_READY => {
                // PDF 连续滚动的缺页已进页缓存：重绘一帧把新页贴出来。
                window::invalidate(hwnd);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                // 1) 先看是不是按在窗口边缘（拖边改大小，1.0.10 加回来）。
                let (x, y) = client_xy(lparam);
                let hit_rect = window::client_rect(hwnd);
                // 滚动条优先于拖边（1.15.5）：右侧滚动条 12px 与外层拖边热区 8px 重叠，
                // 先判边缘会把滑条中段当成拖窗口/改大小 → 用户反馈"滚动条拖不动"。
                if scrollbar_drag_at(hwnd, lparam) {
                    return LRESULT(0);
                }
                // 视频底部进度条优先于拖边改大小：进度条位于客户区最底 12px，
                // 正好和拖边热区重叠，先判边缘会把"点进度条"当成改大小吞掉
                // （用户反馈"点进度条后退失效"）。命中条上就按比例 seek 并直接返回。
                if with_state(|s| s.visible && (s.video.is_some() || s.mpv.is_some()))
                    .unwrap_or(false)
                {
                    let (vx, vy) = client_xy(lparam);
                    let content = content_rect(window::client_rect(hwnd));
                    let bar = window::video_bar_rect(content);
                    let (l, r) = (bar.left, bar.right);
                    if r > l && vy >= bar.top && vy < bar.bottom && vx >= l && vx < r {
                        let dur = match with_state(|s| {
                            s.video
                                .as_ref()
                                .map(|v| v.duration_ms)
                                .or_else(|| s.mpv.as_ref().map(|m| m.duration_ms))
                        }) {
                            Some(Some(d)) => d,
                            _ => 0,
                        };
                        if dur > 0 {
                            let frac = ((vx - l) as f64 / (r - l) as f64).clamp(0.0, 1.0);
                            let target = (dur as f64 * frac).round() as u64;
                            if video_seek_to(target) {
                                return LRESULT(0);
                            }
                        }
                    }
                }
                // 音频同款（1.15.18）：以前音频条只能靠空格/左右键定位，点它没反应——
                // 用户要求"音频的操作逻辑要和视频一样"。命中轨道就按比例定位并直接返回。
                if with_state(|s| s.visible && s.audio.is_some()).unwrap_or(false) {
                    let (ax, ay) = client_xy(lparam);
                    let content = content_rect(window::client_rect(hwnd));
                    let track = window::audio_track_rect(content);
                    if track.right > track.left
                        && ay >= track.top
                        && ay < track.bottom
                        && ax >= track.left
                        && ax < track.right
                    {
                        let dur = audio_progress().map(|(_, d)| d).unwrap_or(0);
                        if dur > 0 {
                            let frac = ((ax - track.left) as f64
                                / (track.right - track.left) as f64)
                                .clamp(0.0, 1.0);
                            let target = (dur as f64 * frac).round() as u64;
                            if audio_seek_to(target) {
                                return LRESULT(0);
                            }
                        }
                    }
                }
                let edges = edges_at(hit_rect, x, y, resize_margin(hwnd));
                // 1.7.4 起埋点：`按下 (x, y) 客户区 WxH 边=?`——"拖边不生效"这类反馈
                // 全看这一条就能分清是"点没到边缘"还是"点根本没进来"。
                log_debug!(
                    SCOPE,
                    "按下 ({}, {}) 客户区 {}x{} 边={}",
                    x,
                    y,
                    hit_rect.right - hit_rect.left,
                    hit_rect.bottom - hit_rect.top,
                    if edges.any() {
                        edges.describe()
                    } else {
                        "无".to_string()
                    }
                );
                if edges.any() {
                    begin_resize(hwnd, edges, lparam);
                    return LRESULT(0);
                }
                // 2) 表格表头的分隔线（1.9.1）：拖列宽/行高。放在"家具"之后、
                //    "拖窗口"之前——按在表头中间仍然是想挪窗口。
                if on_chrome_click(hwnd, lparam) {
                    return LRESULT(0);
                }
                if sheet_resize_start(hwnd, lparam) {
                    LRESULT(0)
                } else if sheet_tab_click(lparam) {
                    // 3) 底部工作表标签（1.9.2）：点了就切表，不吃掉会变成拖窗口。
                    LRESULT(0)
                } else if sheet_click(lparam) {
                    // 3.5) 表格内容区（1.9.4）：点一下选中单元格。只有真点中格子/
                    //      表头才吃掉，非表格内容原样返回 false 继续走"拖窗口"。
                    LRESULT(0)
                } else if archive_click(hwnd, lparam) {
                    // 3) 压缩包行（1.7.3）：选中 + 目录折叠，不吃掉的话会变成拖窗口。
                    LRESULT(0)
                } else if textsel::click_start(hwnd, lparam) {
                    // 文本预览（1.15.6）：落在正文行上就改成“开始选字”，不吃掉会变成拖窗口。
                    LRESULT(0)
                } else {
                    on_drag_start(hwnd, lparam);
                    LRESULT(0)
                }
            }
            WM_LBUTTONDBLCLK => {
                // 1.15.9：视频/音频预览里，鼠标左键双击 = 播放/暂停。
                if playback_active() {
                    playback_toggle();
                }
                // 其它内容双击不做处理（第一次按下已按普通点击走过）。
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                // 表格列宽/行高拖拽（1.9.1）：在拖就只干这件事，别再走悬停/平移。
                if sheet_resize_move(lparam) {
                    return LRESULT(0);
                }
                // 表格选区拖动（1.9.4）：按住左键在格子上划过时扩选。
                if sheet_drag_move(lparam) {
                    return LRESULT(0);
                }
                // 文本选区拖动（1.15.6）：正在拖字时扩选并吞掉鼠标移动。
                if textsel::drag_move(hwnd, lparam) {
                    return LRESULT(0);
                }
                // 悬停只影响顶栏按钮与目录高亮，先更新再走手势分派。
                update_hover(hwnd, lparam);
                // 边缘双向箭头（1.15.15）：见 `sync_edge_cursor` 的注释——
                // 只靠 `WM_SETCURSOR` 在这类窗口上不可靠，必须在这里兜一次。
                sync_edge_cursor(hwnd, lparam);
                on_mouse_move(lparam);
                // 文件夹列表的悬停缩略图卡片（1.16.x）：命中某行就起 400 ms 计时器，
                // 换行/出界立刻收卡片。只做"记状态 + 起停计时器"，画在列表 overlay 里。
                super::archive::thumb_hover_move(hwnd, lparam);
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                // 表格列宽/行高拖拽结束（1.9.1）：尺寸已经写进 state，这里只收尾。
                if sheet_resize_end() {
                    return LRESULT(0);
                }
                // 表格选区拖动结束（1.9.4）。
                if sheet_drag_end() {
                    return LRESULT(0);
                }
                // 文本选区拖动结束（1.15.6）。
                if textsel::drag_end(hwnd) {
                    return LRESULT(0);
                }
                if with_state(|s| std::mem::replace(&mut s.scroll_drag, false)).unwrap_or(false) {
                    window::release_capture();
                }
                // 拖边结束要按新尺寸重画（位图得重新光栅化）。
                if let Some(edges) = with_state(|s| s.resize_edges.take()).flatten() {
                    with_state(|s| s.resize_from = None);
                    finish_resize(edges);
                    return LRESULT(0);
                }
                on_drag_end();
                LRESULT(0)
            }
            WM_RBUTTONDOWN => {
                on_zoom_drag_start(hwnd, lparam);
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                on_zoom_drag_end();
                LRESULT(0)
            }
            WM_CLOSE => {
                close_window(hwnd.0 as isize);
                LRESULT(0)
            }
            // 跟随选中项（1.0.10）：只有我们自己的定时器才处理。
            WM_TIMER if wparam.0 == TIMER_FOLLOW => {
                on_follow_timer();
                LRESULT(0)
            }
            // 渲染看门狗（1.2.0）：只记日志 + 请求取消，绝不阻塞 UI。
            WM_TIMER if wparam.0 == TIMER_WATCHDOG => {
                on_render_watchdog();
                LRESULT(0)
            }
            // 顶栏自动隐藏（2026-12-13）：光标进/出顶部时切换顶栏显隐。
            WM_TIMER if wparam.0 == TIMER_CHROME => {
                super::chrome::on_chrome_hover_tick(hwnd);
                LRESULT(0)
            }
            // 「在其他应用打开」后补置顶（1.15.10 / 1.15.17）：
            // 外部窗可能是置顶窗，会压到本窗前面；这里再补一次覆盖慢启动的程序。
            //
            // 1.15.17：**不再拿"此刻是否已置顶"当条件**。外部程序抢 Z 序时可能顺手把
            // 我们的 `WS_EX_TOPMOST` 清掉（用户反馈"用其他应用打开后预览窗被它盖住"），
            // 而原来那条守卫恰好在这种时候什么都不做——等于只修好了本来就没坏的情况。
            WM_TIMER if wparam.0 == TIMER_RETOPMOST => {
                window::stop_timer(hwnd, TIMER_RETOPMOST);
                retopmost_after_open(hwnd, "300ms");
                window::start_timer(hwnd, TIMER_RETOPMOST_LATE, RETOPMOST_LATE_MS);
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == TIMER_RETOPMOST_LATE => {
                window::stop_timer(hwnd, TIMER_RETOPMOST_LATE);
                retopmost_after_open(hwnd, "1.5s");
                LRESULT(0)
            }
            // 表格 Ctrl+C 轮询（1.9.4）：预览窗拿不到焦点、键盘钩子在这类环境
            // 不一定收得到键，用"光标在预览上 + Ctrl/C 按下"这条判据兜底。
            WM_HOTKEY if wparam.0 as i32 == hotkey::COPY_HOTKEY_ID => {
                // 1.9.4：系统热键收到了 Ctrl+C。光标在预览上就复制，否则把 C 补发出去。
                if preview_cursor_inside() {
                    log_debug!(SCOPE, "HOTKEY Ctrl+C → 复制选中区");
                    // 1.15.6：文本预览优先复制选中文字/全文，其余（表格）回退到单元格复制。
                    if !textsel::copy_command(hwnd) {
                        sheet_copy_selection(hwnd);
                    }
                } else {
                    hotkey::forward_ctrl_c();
                }
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == TIMER_SHEET_KEYS => {
                sheet_poll_ctrl_c(hwnd);
                LRESULT(0)
            }
            // 文件变更自动重载（1.15.x）：开了 auto_reload 才真正干活，否则空转返回。
            WM_TIMER if wparam.0 == TIMER_RELOAD => {
                on_reload_timer();
                LRESULT(0)
            }
            // 图片滚轮缩放补间的一帧（2026-12-19 恢复）：改窗口 + 提交整帧 + 约下一帧。
            WM_TIMER if wparam.0 == TIMER_ZOOM_ANIM => {
                input::zoom_anim_tick(hwnd);
                LRESULT(0)
            }
            // 文件夹列表的悬停缩略图卡片（1.16.x）：400 ms 到点。
            // 一次性计时器（`thumb_hover_due` 里自己停），到点只"标记 + 下单取图 + 重画"。
            WM_TIMER if wparam.0 == TIMER_THUMB => {
                super::archive::thumb_hover_due(hwnd);
                LRESULT(0)
            }
            // 音频进度条（1.7.9）：只重画进度条那一条，整窗不动。
            WM_TIMER if wparam.0 == TIMER_AUDIO => {
                let Some((pos, dur)) = audio_progress() else {
                    window::stop_timer(hwnd, TIMER_AUDIO);
                    with_state(|s| s.audio_ticking = false);
                    return LRESULT(0);
                };
                // 播完了（MCI 停在末尾不再前进）：收掉计时器、给一句提示、进度条复位到 0。
                if dur > 0 && pos + AUDIO_TICK_MS as u64 >= dur {
                    window::stop_timer(hwnd, TIMER_AUDIO);
                    with_state(|s| s.audio_ticking = false);
                    let _ = with_state(|s| s.audio.as_ref().map(|p| p.seek(0)));
                    let content = content_rect(window::client_rect(hwnd));
                    window::paint_audio_bar(hwnd, content, 0, dur, false);
                    show_toast(hwnd, "播放结束");
                    log_debug!(SCOPE, "AUDIO 播放结束（{}ms）", dur);
                    return LRESULT(0);
                }
                paint_audio_now(hwnd);
                LRESULT(0)
            }
            // 视频逐帧播放（1.7.9）：解一帧贴一帧，落后就跳帧。
            WM_TIMER if wparam.0 == TIMER_VIDEO => {
                video_tick(hwnd);
                LRESULT(0)
            }
            // libmpv 后端（1.15.9）：50ms 只刷顶栏与进度条，画面由 mpv 子窗口自绘。
            WM_TIMER if wparam.0 == TIMER_MPV => {
                video_tick(hwnd);
                LRESULT(0)
            }
            // 顶栏提示到期（1.7.4）：擦掉那一句话，并把顶栏重画一次。
            WM_TIMER if wparam.0 == TIMER_TOAST => {
                with_state(|s| s.toast = None);
                window::stop_timer(hwnd, TIMER_TOAST);
                window::invalidate(hwnd);
                LRESULT(0)
            }
            // 接管处理器输入（1.7.4）：等首帧画完再关，给它留出 DoPreview 的时间。
            WM_TIMER if wparam.0 == TIMER_SHELL_INPUT => {
                window::stop_timer(hwnd, TIMER_SHELL_INPUT);
                // 轮询"内容真的画出来了吗"（1.7.7）。判据 = 内容区里最大那块可见后代窗口
                // 占到 50% 以上；到点没收尾就再等 120 ms，最多 3 s（`SHELL_POLL_MAX`）。
                let content = content_rect(window::client_rect(hwnd));
                let (ratio, has_preview) = with_state(|s| {
                    (
                        s.shell_preview
                            .as_ref()
                            .map(|handle| handle.visible_area(content))
                            .unwrap_or(0),
                        s.shell_preview.is_some(),
                    )
                })
                .unwrap_or((0, false));
                let poll = with_state(|s| {
                    s.shell_poll = s.shell_poll.saturating_add(1);
                    s.shell_poll
                })
                .unwrap_or(0);
                let ready = ratio >= 50 || !has_preview || poll >= SHELL_POLL_MAX;
                if !ready {
                    window::start_timer(hwnd, TIMER_SHELL_INPUT, SHELL_POLL_MS);
                    return LRESULT(0);
                }
                log_debug!(SCOPE, "SHELL 就绪：内容占 {ratio}%（轮询 {poll} 次）");
                // 只有 PPT 接管输入（翻页由我们计数）；Excel/Word 必须让处理器自己收鼠标——
                // 禁用宿主 `EnableWindow(FALSE)` 会连子窗口一起禁掉，用户点不到单元格、
                // 拖不了滚动条（1.8.1 用户反馈"Excel 焦点进去后左键选不中单元格"）。
                if with_state(|s| s.shell_input_pending).unwrap_or(false) {
                    let owns = with_state(|s| s.shell_owns_input).unwrap_or(false);
                    if owns {
                        with_state(|s| {
                            if let Some(handle) = s.shell_preview.as_mut() {
                                handle.take_over_input();
                            }
                        });
                    }
                    with_state(|s| s.shell_input_pending = false);
                }
                // 一打开就把"UI 激活"做完（1.8.1）：`IPreviewHandler::SetFocus` 在
                // `WM_ACTIVATE`/`WM_SETFOCUS` 里调会被拒（`0x8001010D` 输入同步呼叫），
                // 只有从定时器这种"退栈后"的地方才调得通。做完这一步，用户**第一次**点
                // 单元格就能选中，不必先点一下"激活"。只有非 PPT 走这条（PPT 由我们接管翻页）。
                if !with_state(|s| s.shell_owns_input).unwrap_or(false) {
                    focus_shell_content();
                }
                // 冻帧解除（1.7.6）：内容已经画出来，可以整窗重画。
                if with_state(|s| s.hold_frame).unwrap_or(false) {
                    with_state(|s| s.hold_frame = false);
                    window::invalidate(hwnd);
                }
                LRESULT(0)
            }
            // 换帧（1.7.6）：到点把"盖住"的旧处理器卸掉，露出新处理器的首帧。
            WM_TIMER if wparam.0 == TIMER_SHELL_SWAP => {
                window::stop_timer(hwnd, TIMER_SHELL_SWAP);
                // 换帧不再"死等 260 ms"（1.7.8）：Excel 的 `DoPreview` 要 768 ms，
                // 掀开得太早会露出还没画完的白/黑底（用户说的"Office 之间切换有黑边"）。
                // 判据同 `TIMER_SHELL_INPUT`：新处理器内容占到 50% 才掀开，最多等 1.8 s。
                let content = content_rect(window::client_rect(hwnd));
                let (ratio, has_preview) = with_state(|s| {
                    (
                        s.shell_preview
                            .as_ref()
                            .map(|handle| handle.visible_area(content))
                            .unwrap_or(0),
                        s.shell_preview.is_some(),
                    )
                })
                .unwrap_or((0, false));
                let waited = with_state(|s| {
                    s.shell_poll = s.shell_poll.saturating_add(1);
                    s.shell_poll
                })
                .unwrap_or(0);
                if has_preview && ratio < 50 && waited < 15 {
                    window::start_timer(hwnd, TIMER_SHELL_SWAP, SHELL_POLL_MS);
                    return LRESULT(0);
                }
                let cover = with_state(|s| s.shell_cover.take()).flatten();
                if cover.is_some() {
                    retire_shell_preview(cover);
                    with_state(|s| s.hold_frame = false);
                    window::invalidate(hwnd);
                    log_debug!(SCOPE, "换帧：卸掉遮盖的旧内容（新内容占 {ratio}%）");
                }
                LRESULT(0)
            }
            // 光标形状（1.0.10）：无边框窗口 + 边缘拖拽，系统完全不知道"这里能拖"，
            // 必须自己换指针，否则用户看不出边可以抓。
            WM_SETCURSOR => {
                let over = window::cursor_pos()
                    .map(|(cx, cy)| {
                        // 1.15.16 修：`window_rect` 是**屏幕**坐标，`cursor_pos` 也是屏幕坐标，
                        // 直接比。以前减了 `rc.left/top`（换成客户区坐标）又去跟屏幕矩形比，
                        // 判定区被平移了一个窗口原点：真边框上判成"没命中" → 系统随后把
                        // 光标刷回箭头，悬停时双向箭头一明一暗地闪。
                        let rc = window::window_rect(hwnd);
                        edges_at(rc, cx, cy, resize_margin(hwnd))
                    })
                    .unwrap_or_default();
                let dragging = with_state(|s| s.resize_edges).flatten().unwrap_or_default();
                let kind = if dragging.any() {
                    dragging.cursor()
                } else if with_state(|s| s.drag_from.is_some()).unwrap_or(false) {
                    // 1.15.13：按住拖动窗口位置时用「小手」。
                    window::CursorKind::Hand
                } else {
                    over.cursor()
                };
                // 光标变了才记（1.15.15）：这是"边缘有没有双向箭头"唯一能事后取证的东西。
                // 注意 `resize_margin` 自己会进 `STATE` 锁，必须在下面这个闭包**外面**取。
                let margin = resize_margin(hwnd);
                with_state(|s| {
                    if s.cursor_kind != Some(kind) {
                        log_debug!(
                            SCOPE,
                            "CURSOR {:?} -> {:?}（边缘 {:?}，margin {}）",
                            s.cursor_kind,
                            kind,
                            over,
                            margin
                        );
                        s.cursor_kind = Some(kind);
                    }
                });
                if window::set_cursor(kind) {
                    LRESULT(1)
                } else {
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
            }
            WM_DESTROY => {
                // 悬停卡片与缩略图广播表（1.16.x）：先清本窗状态、再摘句柄，
                // 免得后台线程往一个正在销毁的窗口投消息。
                super::archive::thumb_hide(hwnd);
                qlr_platform::thumbnail::detach_window(hwnd);
                // 对比模式：只有宿主窗销毁才退出进程；预览窗销毁只注销它自己的会话。
                // 注意按 **hwnd 本身** 作 key（不能用 s.preview：被锁窗销毁时会话已被移除，
                // resolve 会回退到驱动窗，误它的 key）。
                let is_host =
                    with_state(|s| s.host.raw().0 as isize == hwnd.0 as isize).unwrap_or(true);
                if is_host {
                    window::post_quit();
                } else {
                    let key = hwnd.0 as isize;
                    drop_session(key);
                    if driver() == Some(key) {
                        set_driver(None);
                    }
                    // 一次性模式：预览窗被销毁（不是正常隐藏）同样结束消息泵。
                    if ONE_SHOT.load(Ordering::Relaxed) {
                        window::post_quit();
                    }
                }
                LRESULT(0)
            }
            // 窗口尺寸变了：**投递**一条消息，等这条同步呼叫退栈后再对齐系统预览处理器（1.7.9）。
            //
            // 症状：把 Office 预览窗拉宽，右边/下边留一条白（用户反馈「窗口伸缩会引起白边」）。
            // 原因：内容其实是处理器自己建的子窗口，不会跟着我们的窗口变（窗口树
            // `FilePreview.ChildHost → EXCEL9 → EXCEL7`，宿主撑大了，`EXCEL7` 还是旧尺寸）。
            // 为什么不能在这里直接干：`SetWindowPos` 派发的 `WM_SIZE` 在输入同步呼叫里，
            // 那时进 COM 会被系统拒（0x8001010D），见 `ipc::WM_QLR_SHELLFIT` 的注释。
            // 拖边过程中不同步：每像素一次重开太慢，`finish_resize` 里再投一次。
            WM_SIZE => {
                // 改大小：悬停卡片立刻收（1.16.x）——卡片位置是按客户区算的，旧位置会飘。
                super::archive::thumb_hide(hwnd);
                if with_state(|s| s.resize_edges.is_none()).unwrap_or(true) {
                    window::post(hwnd, ipc::WM_QLR_SHELLFIT);
                }
                let out = DefWindowProcW(hwnd, msg, wparam, lparam);
                // 视频内容要么是 mpv 的独立子窗口、要么是位图通道：窗口尺寸一变，必须立刻把
                // 子窗对齐到新的画面区并整窗重画顶栏+进度条，否则拖边/滚轮缩放时画面边缘、
                // 顶栏和底部进度条会和窗口错位（用户 1.15.9 反馈的"贴合/顶栏缩放"问题）。
                if with_state(|s| s.mpv.is_some() || s.video.is_some()).unwrap_or(false) {
                    log_debug!(
                        SCOPE,
                        "VIDEO WM_SIZE t={} w={} h={}",
                        window::now_ms(),
                        (lparam.0 & 0xFFFF) as i32,
                        ((lparam.0 >> 16) & 0xFFFF) as i32
                    );
                    super::media::sync_mpv_surface(hwnd);
                    super::chrome::repaint(hwnd);
                } else if with_state(|s| s.resize_edges.is_some()).unwrap_or(false) {
                    // 非视频（文本/PDF/Markdown/表格/压缩包…）改大小时整窗作废（1.15.15）：
                    // Windows 只把"新露出来那条"标脏，顶栏右侧按钮、右侧滚动条的滑块都
                    // 在**旧位置**上留了像素，观感就是顶栏/滚动条被重画了两遍（用户反馈
                    // "重复渲染顶栏与侧边滚动条"）。`paint_doc_impl` 本来就是离屏合成
                    // 后整窗 BitBlt，只是 DC 被 `BeginPaint` 裁到更新区；整窗标脏后
                    // 一次全落地，不会再有残影。
                    window::invalidate(hwnd);
                }
                out
            }
            // 一次性模式（无全局键盘钩子）：窗口被点击激活后，键盘消息直接到这里。
            // Esc = 关闭预览（--pin 时按「阻止关闭」拦下）；页码输入中先交给输入框；
            // 其余已知查看键复用原 on_hotkey 逻辑（翻页/缩放/播放/复制/滚动）。
            WM_KEYDOWN | WM_SYSKEYDOWN
                if ONE_SHOT.load(Ordering::Relaxed)
                    && with_state(|s| s.host.raw().0 as isize != hwnd.0 as isize)
                        .unwrap_or(true) =>
            {
                let vk = wparam.0;
                if with_state(|s| s.page_edit.is_some()).unwrap_or(false) && page_edit_key(vk) {
                    return LRESULT(0);
                }
                if vk == 0x1B {
                    if !close_blocked("Esc") {
                        close_window(hwnd.0 as isize);
                    }
                    return LRESULT(0);
                }
                let ctrl_c = vk == 0x43 && hotkey::ctrl_c_state().0;
                let handled = ctrl_c
                    || matches!(
                        vk,
                        0x20 | 0x50
                            | 0x25
                            | 0x26
                            | 0x27
                            | 0x28
                            | 0x21
                            | 0x22
                            | 0xBB
                            | 0x6B
                            | 0xBD
                            | 0x6D
                            | 0x30
                            | 0x60
                    );
                if handled {
                    on_hotkey(vk, window::now_ms());
                    LRESULT(0)
                } else {
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
            }
            // 视频窗被点击激活后，键盘消息会直接投递到本窗口（1.15.9）。全局钩子如果
            // 因为前台判据 / 权限没吃到，这里兜底：只接播放相关的 6 个键，别的一律走默认。
            WM_KEYDOWN | WM_SYSKEYDOWN
                if matches!(wparam.0, 0x20 | 0x50 | 0x25 | 0x26 | 0x27 | 0x28)
                    && with_state(|s| s.video.is_some() || s.mpv.is_some()).unwrap_or(false) =>
            {
                on_hotkey(wparam.0, window::now_ms());
                LRESULT(0)
            }
            // 点窗口就是要"激活它"（1.7.8）。
            //
            // 背景：Word/Excel 的预览是 OLE 就地激活对象，**容器不活、它就不收滚轮**
            // （用户实测：点一下预览窗再滚就能滚，且要求"点一下就立刻把焦点放进去"）。
            // 这里返回 MA_ACTIVATE(1) 让窗口正常激活，并把焦点交给处理器的内容子窗口，
            // 这样滚轮/滚动条/选区立刻可用，不用用户再点一次。
            //
            // 1.7.9 修：原来返回的是 2 = `MA_ACTIVATEANDEAT`（激活**并吞掉**这次点击）——
            // 于是"未激活的窗口上的第一次点击"永远到不了 `WM_LBUTTONDOWN`，拖边改大小
            // 只有第二次才生效（用户报的「拖边失效」）。
            WM_MOUSEACTIVATE => {
                // 这里**不**把焦点转交处理器（1.8.1）：`IPreviewHandler::SetFocus` 是 COM 调用，
                // 会把消息泵回我们自己，正好把"这次点击"吃掉——用户要连点两下才能选中单元格。
                // 焦点改在后面的 `WM_ACTIVATE` / `WM_SETFOCUS` 里给（那两条一定在点击落地前到）。
                LRESULT(1) // MA_ACTIVATE
            }
            // 点预览窗会先激活它、再给它焦点（1.7.8）：这两处都要把焦点转交给处理器的
            // 内容子窗口，否则 Excel/Word 的滚轮仍然不动（实测：`WM_MOUSEACTIVATE` 有时压根不来，
            // 但 `WM_ACTIVATE` / `WM_SETFOCUS` 一定会来）。
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) != 0 {
                    focus_shell_content();
                } else {
                    // 失活（用户切到别的窗口）：悬停卡片立刻收，别让它挂在别人的窗口下面。
                    super::archive::thumb_hide(hwnd);
                    // 1.15.17：置顶窗失活后必须仍然盖在别人上面。外部程序（照片/播放器/
                    // Electron 应用）抢前台时偶尔会把我们的 `WS_EX_TOPMOST` 一起清掉；
                    // 而"失活"是每次切走都会来的确定时机，比一次性定时器可靠得多。
                    // 关了置顶（且不是视频）的人不受影响：判据还是 config.topmost。
                    if with_state(|s| s.config.topmost || s.video.is_some() || s.mpv.is_some())
                        .unwrap_or(false)
                    {
                        retopmost_after_open(hwnd, "失活");
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_SETFOCUS => {
                focus_shell_content();
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
