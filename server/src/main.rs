//! botd, the ZevBot server: the web app and its API, the bots with their chats and memories, and
//! the runs that do their work.

mod about;
mod adapters;
mod agents;
mod ai;
mod app_actions;
mod app_update;
mod bookmarks;
mod bot_api;
mod broker;
mod broker_files;
mod claude_relay;
mod codemap;
mod colab;
mod composio;
mod computer_bridge;
mod gpu;
mod jobs;
mod workload;
mod effort;
mod preview;
mod busy;
mod context;
mod delegation;
mod drift;
mod dsml;
mod facts;
mod status;
mod install;
mod sites;
mod templates;
mod connections;
mod cron;
mod mailwatch;
mod memory;
mod db;
mod edit;
mod egress;
mod files;
mod gmail;
mod integrations;
mod file_window;
mod limits;
mod linkedin;
mod meta;
mod momentum;
mod owner_auth;
mod plan;
mod poster;
mod push;
mod recording;
mod repo;
mod reports;
mod review;
mod room;
mod rounds;
mod routine_api;
mod hostjobs;
mod http;
mod resume;
mod runner;
mod s3;
mod storage;
mod sandbox;
mod cgroups;
mod tidy;
mod screen;
mod security;
mod shown;
mod server_guard;
mod skills;
mod team;
mod consent;
mod content;
mod article_planner;
mod planner;
mod queue;
mod render;
mod studio;
mod studio_media;
mod browser_guard;
mod browser_journal;
mod browser_profiles;
mod web_files;
mod websites;
mod tiktok;
mod youtube;
mod projects;
mod ads;
mod vault;
mod video_pipeline;
mod video_qa;
mod video_visual_checks;
mod vision;
mod voice;
mod voice_call;
mod voice_call_helpers;
mod voice_live;
mod voice_typing;
mod workspace_actions;

use axum::extract::{Path, Query, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use db::Db;
use runner::{App, Config};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bot_api::{bot_patch, need_bot};
use http::{ApiError, Res, bad, not_found, same};

type AppState = Arc<App>;

static PASSWORD: OnceLock<String> = OnceLock::new();

const COLORS: [&str; 18] = [
    "#059669", "#10b981", "#84cc16", "#0d9488", "#06b6d4", "#0ea5e9", "#2563eb", "#4f46e5", "#7c3aed",
    "#d946ef", "#ec4899", "#fb7185", "#e11d48", "#ef4444", "#f97316", "#f59e0b", "#eab308", "#475569",
];
const SHAPES: [&str; 18] = [
    "orb", "squircle", "cloud", "droplet", "gem", "capsule", "clover", "hex",
    // Legacy shape aliases kept for backwards compatibility
    "waddle", "drop", "bean", "onigiri", "peanut", "pebble", "square", "jelly", "gear", "heart",
];

/// A setting from the environment; an empty one counts as not set.
fn env(key: &str, usual: &str) -> String {
    match std::env::var(key) {
        Ok(value) if !value.is_empty() => value,
        _ => usual.to_owned(),
    }
}

/// Bytes nobody can guess, from the operating system.
pub fn random_bytes(count: usize) -> Vec<u8> {
    use std::io::Read;
    let mut bytes = Vec::with_capacity(count);
    let source = std::fs::File::open("/dev/urandom").expect("the system's random source");
    source.take(count as u64).read_to_end(&mut bytes).expect("random bytes");
    assert_eq!(bytes.len(), count, "too few random bytes");
    bytes
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |text, byte| text + &format!("{byte:02x}"))
}

/// Eight characters: enough to tell bots, routines and jobs apart.
pub fn short_id() -> String {
    hex(&random_bytes(4))
}

fn pick<'a>(from: &[&'a str]) -> &'a str {
    let lot = usize::from(random_bytes(1)[0]);
    from[lot % from.len()]
}

/// Blocking threads (DNS lookups, files, processes) stay alive once started, and one is started
/// before anything else runs. Tokio panics in `spawn_blocking` only when the OS refuses a new
/// thread while the pool has none, so a pool that never empties can't panic when child jobs use
/// up the service's thread limit: the lookup waits for the idle thread instead.
const BLOCKING_KEEP_ALIVE: Duration = Duration::from_secs(365 * 24 * 3600);

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        return println!("ZevBot {}", about::VERSION);
    }
    cgroups::start();
    let runtime = runtime();
    runtime.block_on(serve());
}

pub(crate) fn runtime() -> tokio::runtime::Runtime {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("zev-rt")
        .thread_keep_alive(BLOCKING_KEEP_ALIVE)
        .build()
        .expect("start the async runtime");
    // Two warm blocking threads: a lookup always finds one even when the OS refuses new threads.
    runtime.block_on(async {
        let a = tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(20)));
        let b = tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(20)));
        let _ = tokio::join!(a, b);
    });
    runtime
}

/// Ends the program with a sentence the person who set it up can act on.
fn refuse(why: &str) -> ! {
    eprintln!("ZevBot cannot start: {why}");
    std::process::exit(1)
}

/// Stops a setup that would leave the bots, or the owner's data, open to strangers.
fn check_setup(host: &str, password: &str, harness: &str) {
    let only_here = matches!(host, "127.0.0.1" | "::1" | "localhost");
    if password.is_empty() && !only_here {
        refuse("set AUTH_PASSWORD before you let other machines reach it (HOST).");
    }
    if broker::enabled() {
        if password.is_empty() {
            refuse("ENFORCE_ACTIONS needs AUTH_PASSWORD, so that only you can approve.");
        }
        let origin = env("ZEV_OWNER_ORIGIN", "");
        if vault::origin(&origin).is_err() {
            refuse("ENFORCE_ACTIONS needs ZEV_OWNER_ORIGIN, the https address you open ZevBot at.");
        }
    }
    if !adapters::NAMES.contains(&harness) {
        refuse(&format!("DEFAULT_HARNESS is \"{harness}\"; it can be {}.", adapters::NAMES.join(", ")));
    }
}

/// A folder from the settings, as a full path, made if it is not there yet.
fn folder(key: &str, usual: &str) -> PathBuf {
    let wanted = env(key, usual);
    let made = std::path::absolute(&wanted).and_then(|path| std::fs::create_dir_all(&path).map(|()| path));
    made.unwrap_or_else(|problem| refuse(&format!("the folder {wanted} ({key}) cannot be used: {problem}")))
}

async fn serve() {
    let (host, password) = (env("HOST", "127.0.0.1"), env("AUTH_PASSWORD", ""));
    let default_harness = env("DEFAULT_HARNESS", "claude");
    let Ok(port) = env("PORT", "3000").parse::<u16>() else { refuse("PORT is not a port number.") };
    check_setup(&host, &password, &default_harness);
    web_files::serve_from(std::env::var_os("WEB_DIR").map(PathBuf::from));

    let data_dir = folder("DATA_DIR", "data");
    install::set_data_dir(&data_dir);
    if owner_auth::enabled() {
        owner_auth::initialize(&data_dir, &password).expect("initialize owner login");
    }
    PASSWORD.set(password).expect("the server starts once");
    let db = Db::open(&data_dir.join("app.sqlite")).unwrap_or_else(|e| refuse(&format!("the database cannot be opened: {e}")));
    let screens = screen::Screens::from_env(data_dir.join("screens"));
    // `botctl` is installed beside this program.
    let programs = std::env::current_exe().ok().and_then(|me| me.parent().map(PathBuf::from));
    let settings = Config {
        workspace: folder("WORKSPACE_DIR", "workspace"),
        data_dir,
        bin_dir: programs.expect("the folder of this program"),
        user_name: env("USER_NAME", "the user"),
        default_harness,
        run_timeout: runner::parse_run_timeout(&env("RUN_TIMEOUT_MINUTES", "0")),
        // Bots call back over this machine only, with a token that lives as long as the server.
        api_url: format!("http://127.0.0.1:{port}"),
        bot_token: hex(&random_bytes(24)),
    };
    let app = App::new(db, settings, screens);

    // First start: create the primary Bot.
    if app.db.bots().is_empty() {
        let name = env("PRIMARY_BOT_NAME", "ZevBot");
        let bot = app.db.create_bot(
            &name,
            "#f5f5f5",
            "orb",
            &app.cfg.default_harness,
            None,
            true,
        );
        app.init_bot_files(&bot);
        templates::teach_main_bot(&app, &bot);
    }

    let api = api_router();
    let router = Router::new()
        .nest("/api", api)
        .route("/oauth/gmail/callback", get(gmail::callback))
        .route("/oauth/meta/callback", get(meta::callback))
        .route("/oauth/youtube/callback", get(youtube::callback))
        .route("/oauth/colab/callback", get(colab::callback))
        .route("/oauth/colab/start", get(colab::begin))
        .route("/oauth/linkedin/callback", get(linkedin::callback))
        .route("/oauth/tiktok/callback", get(tiktok::callback))
        .route("/oauth/google-sites/callback", get(websites::oauth_callback))
        .route("/report/{id}", get(reports::page))
        .route("/report.css", get(reports::style))
        .route("/report.js", get(reports::script))
        .fallback(get(web_files::file))
        .layer(middleware::from_fn_with_state(app.clone(), auth))
        .route("/healthz", get(|| async { Json(json!({ "ok": true })) }))
        // Post media Meta and TikTok fetch: unguessable names, a few hours only (ADR 0029, 0033).
        .route("/media/{name}", get(meta::media))
        .layer(middleware::from_fn(security::protect))
        .with_state(app.clone());

    if broker::enabled() {
        egress::start(&app.cfg.data_dir)
            .await
            .expect("start isolated public egress proxy");
        claude_relay::start(&app.cfg.data_dir)
            .await
            .expect("start the local Claude relay");
    }
    app.recover();
    cron::start(app.clone());
    planner::start(app.clone());
    article_planner::start(app.clone());
    projects::start(app.clone());
    adapters::claude_session::cleanup_orphans(&app.cfg.data_dir);
    queue::start(app.clone());
    mailwatch::start(app.clone());
    websites::start_sync(app.clone());
    ai::start_refresh(app.clone());
    runner::watch_runs(app.clone());
    agents::start_ticker(app.clone());
    computer_bridge::start(&app.db);
    colab::start(app.clone());
    limits::start(app.clone());
    about::start(app.clone());
    storage::spawn_background(app.clone());
    tidy::start(app.clone());
    let sandbox_app = app.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            sandbox::reap(&sandbox_app).await;
        }
    });
    if app.screens.is_some() {
        let app = app.clone();
        tokio::spawn(async move {
            let mut minutes = tokio::time::interval(Duration::from_secs(60));
            while let Some(screens) = &app.screens {
                minutes.tick().await;
                screens.reap(|bot| team::screen_busy(&app, bot)).await;
            }
        });
    }

    let listener = tokio::net::TcpListener::bind((host.as_str(), port)).await;
    let listener = listener.unwrap_or_else(|e| refuse(&format!("{host}:{port} is not free: {e}")));
    let found = adapters::installed();
    println!("ZevBot is at http://{host}:{port}");
    println!("AI programs found: {}", if found.is_empty() { "none".into() } else { found.join(", ") });
    if app.screens.is_some() {
        println!("Screens: on.");
    } else {
        println!("The bots have no screens of their own; for those, install Xvfb and openbox.");
    }
    tokio::spawn(leave_in_order(app.clone()));

    axum::serve(listener, router).await.unwrap();
}

/// Waits for the service manager or Ctrl+C. Runs get six seconds to stop; what was still queued
/// goes on at the next start.
async fn leave_in_order(app: AppState) {
    use tokio::signal::unix::{SignalKind, signal};
    let mut service = signal(SignalKind::terminate()).expect("listen for SIGTERM");
    tokio::select! {
        _ = service.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
    app.shutdown();
    let quiet = async {
        while !app.is_idle() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(6), quiet).await;
    std::process::exit(0);
}

/// Every owner API route. The website uses it under /api; ZevBot's app tool calls it in-process
/// (app_actions.rs), so a bot can do whatever the website can, within that module's limits.
pub(crate) fn api_router() -> Router<AppState> {
    Router::new()
        .route(
            "/push",
            get(push::status)
                .post(push::subscribe)
                .delete(push::unsubscribe),
        )
        .route("/push/test", post(push::test))
        .route("/notifications", get(push::recent))
        .route("/about", get(about::get))
        .route("/about/check", post(about::check_now))
        .route("/about/update", post(about::update))
        .route("/about/star", post(about::star))
        .route("/app/android/update", get(app_update::metadata))
        .route("/app/android/apk", get(app_update::download_apk))
        .route("/ai", get(ai::list).post(ai::configure))
        .route("/ai/fallback", axum::routing::put(ai::set_fallback))
        .route("/ai/{id}", axum::routing::delete(ai::remove))
        .route(
            "/ai/{kind}/login",
            post(adapters::cli_model::login).get(adapters::cli_model::login_status),
        )
        .route("/ai/{kind}/code", post(adapters::cli_model::submit_code))
        .route("/ai/{kind}/token", post(adapters::cli_model::save_token))
        .route("/ai/{kind}/refresh", post(ai::refresh))
        .route("/ai/{id}/models", axum::routing::put(ai::set_extra_models))
        .route("/auth/login", post(owner_auth::login))
        .route("/auth/verify", post(owner_auth::verify))
        .route("/auth/status", get(owner_auth::status))
        .route("/auth/setup", post(owner_auth::setup))
        .route("/auth/confirm", post(owner_auth::confirm))
        .route("/auth/account", patch(owner_auth::update))
        .route("/auth/logout", post(owner_auth::logout))
        .route("/auth/check", get(owner_auth::check))
        .route("/state", get(state))
        .route("/voice-typing", post(voice_typing::handle).layer(axum::extract::DefaultBodyLimit::max(voice_typing::VOICE_TYPING_MAX_BYTES + 256 * 1024)))
        .route("/voice-typing/clean", post(voice_typing::handle_clean))
        .route("/voice-live", get(voice_live::handle))
        .route("/voice-live/check", get(voice_live::check))
        .route("/voice/catalog", get(voice_call::catalog))
        .route("/voice/preview", post(voice_call::preview))
        .route("/voice/call", get(voice_call::handle_call))
        .route("/bots/{id}/voice", get(voice_call::get_voice).put(voice_call::update_voice))
        .route("/desktop/nodes", get(computer_bridge::get_nodes))
        .route("/desktop/connect", get(computer_bridge::connect_ws))
        .route("/desktop/policy", get(computer_bridge::get_policy).put(computer_bridge::put_policy))
        .route("/desktop/execute", post(computer_bridge::execute))
        .route("/preferences/default-model", patch(set_default_model))
        .route("/preferences/provider", get(get_provider).put(set_provider))
        .route("/preferences/media", get(get_media).put(set_media))
        .route("/settings/integrations", get(integrations::get).put(integrations::save))
        .route("/settings/storage", get(storage::get_settings).put(storage::put_settings))
        .route("/settings/storage/test", post(storage::test_connection))
        .route("/settings/storage/migrate", post(storage::trigger_migrate))
        .route("/settings/storage/recall", post(storage::trigger_recall))
        .route("/settings/storage/evict", post(storage::trigger_evict))
        .route("/settings/storage/cancel", post(storage::cancel_job))
        .route("/routines", get(routine_api::all_routines))
        .route("/jobs", get(list_jobs).post(add_job))
        .route("/jobs/{id}/cancel", post(cancel_job))
        .route("/jobs/{id}/retry", post(retry_job))
        .route(
            "/preferences/permissions",
            get(get_permissions).put(set_permissions),
        )
        .route("/vault", get(vault::list).post(vault::save))
        .route("/vault/{id}", axum::routing::delete(vault::delete))
        .route("/bots/{id}/logins/{message}", post(vault::submit))
        .route(
            "/connections",
            get(connections::list).post(connections::link),
        )
        .route("/connections/catalog", get(connections::catalog))
        .route("/connections/logo/{app}", get(app_logo))
        .route(
            "/connections/gmail",
            get(gmail::status)
                .put(gmail::configure)
                .delete(gmail::disconnect),
        )
        .route("/connections/gmail/connect", post(gmail::connect))
        .route(
            "/connections/meta",
            get(meta::status).put(meta::configure).delete(meta::disconnect),
        )
        .route("/connections/meta/connect", post(meta::connect))
        .route("/connections/meta/refresh", post(meta::refresh))
        .route("/connections/meta/link", post(meta::link))
        .route(
            "/connections/youtube",
            get(youtube::status).put(youtube::configure).delete(youtube::disconnect),
        )
        .route("/connections/colab", get(colab::status).put(colab::configure).delete(colab::disconnect))
        .route("/connections/colab/connect", post(colab::connect))
        .route("/connections/youtube/connect", post(youtube::connect))
        .route("/connections/youtube/refresh", post(youtube::refresh))
        .route("/connections/youtube/link", post(youtube::link))
        .route(
            "/connections/linkedin",
            get(linkedin::status).put(linkedin::configure).delete(linkedin::disconnect),
        )
        .route("/connections/linkedin/connect", post(linkedin::connect))
        .route("/connections/linkedin/refresh", post(linkedin::refresh))
        .route("/connections/linkedin/link", post(linkedin::link))
        .route("/connections/linkedin/profile", get(linkedin::profile))
        .route(
            "/connections/tiktok",
            get(tiktok::status).put(tiktok::configure).delete(tiktok::disconnect),
        )
        .route("/connections/tiktok/connect", post(tiktok::connect))
        .route("/connections/tiktok/refresh", post(tiktok::refresh))
        .route("/connections/tiktok/link", post(tiktok::link))
        .route("/connections/tiktok/profile", get(tiktok::profile))
        .route(
            "/connections/google-sites",
            get(websites::oauth_status).put(websites::oauth_configure).delete(websites::oauth_disconnect),
        )
        .route("/connections/google-sites/connect", post(websites::oauth_connect))
        .route("/connections/google-sites/refresh", post(websites::oauth_refresh))
        .route("/gmail", post(connections::gmail))
        .route("/events", get(web_files::events))
        .route("/harnesses/{name}/models", get(list_models))
        .route("/harnesses/{name}/usage", get(harness_usage))
        .route("/bots", get(bot_api::list_bots).post(create_bot))
        .route("/sections", post(create_section))
        .route("/delegations", get(list_delegations))
        .route("/agents", get(list_agents))
        .route("/agents/{id}/stop", post(stop_agent))
        .route("/planner", get(planner::overview))
        .route("/planner/settings", patch(planner::update_settings))
        .route("/planner/brands", post(planner::add_brand))
        .route("/planner/brands/{id}", patch(planner::update_brand).delete(planner::delete_brand))
        .route("/planner/profiles", post(planner::add_profile))
        .route("/planner/profiles/{id}", axum::routing::delete(planner::delete_profile))
        .route("/planner/posts", post(planner::add_post))
        .route(
            "/planner/media",
            post(planner::upload_media).layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route("/planner/posts/{id}", patch(planner::update_post).delete(planner::delete_post))
        .route("/stats", get(planner::stats))
        .route("/stats/refresh", post(planner::refresh_stats))
        .route("/stats/posts", get(planner::stats_posts))
        .route("/planner/posts/{id}/update-remote", post(planner::update_remote_post))
        .route("/planner/posts/{id}/proof", post(planner::set_post_proof))
        .route("/planner/posts/{id}/stats", post(planner::add_post_stats))
        .route("/bot-templates", get(templates::list))
        .route("/bots/import", post(templates::import))
        .route("/bots/{id}/export", get(templates::export))
        .route("/content-sites", get(sites::list))
        .route("/content-sites/{id}", axum::routing::put(sites::put).delete(sites::remove))
        .route("/article-planner/posts", get(article_planner::list_posts).post(article_planner::create_post))
        .route("/article-planner/posts/{id}", get(article_planner::get_post).patch(article_planner::update_post).delete(article_planner::delete_post))
        .route("/article-planner/posts/{id}/schedule", post(article_planner::schedule_post))
        .route("/article-planner/posts/{id}/publish-now", post(article_planner::publish_now))
        .route("/article-planner/lint", post(article_planner::lint_preview))
        .route("/content/overview", get(studio::overview))
        .route("/content/styles", get(studio::list_styles).post(studio::add_style))
        .route("/content/styles/{id}", patch(studio::update_style).delete(studio::delete_style))
        .route("/content/videos", get(studio::list_videos).post(studio::add_video))
        .route("/content/videos/{id}", patch(studio::update_video).delete(studio::delete_video))
        .route("/content/ideas", get(studio::list_ideas).post(studio::add_idea))
        .route("/content/ideas/{id}", patch(studio::update_idea).delete(studio::delete_idea))
        .route("/content/reels", get(studio::list_reels).post(studio::add_reel))
        .route("/content/reels/{id}", patch(studio::update_reel).delete(studio::delete_reel))
        .route("/content/reels/{id}/make", post(studio::make_reel))
        .route("/content/reels/{id}/render", post(studio::render_reel))
        .route("/content/reels/{id}/schedule", post(studio::schedule_reel))
        .route("/content/{area}/{id}/play", get(studio_media::play))
        .route("/content/{area}/{id}/poster", get(studio_media::poster))
        .route("/content/cleanup", post(studio::cleanup_reels))
        .route("/content/media/{kind}/{file}", get(studio::media_file))
        .route("/projects", get(projects::overview).post(projects::add_project))
        .route("/projects/{id}", patch(projects::update_project).delete(projects::delete_project))
        .route("/projects/{id}/items", post(projects::add_item))
        .route("/work/{id}", patch(projects::update_item).delete(projects::delete_item))
        .route("/work/{id}/start", post(projects::start_item))
        .route("/ads", get(ads::overview))
        .route("/ads/settings", patch(ads::update_settings))
        .route("/ads/accounts", post(ads::add_account))
        .route("/ads/accounts/{id}", patch(ads::update_account).delete(ads::delete_account))
        .route("/ads/refresh", post(ads::refresh))
        .route("/ads/meta/live", post(ads::meta_live))
        .route("/ads/meta/launch", post(meta::launch))

        .route("/ads/requests/{id}", post(ads::decide))
        .route("/ads/plans", get(ads::list_plans).post(ads::add_plan))
        .route("/ads/plans/{id}", axum::routing::delete(ads::delete_plan))
        .route("/ads/plans/{id}/decide", post(ads::decide_plan))
        .route("/websites/overview", get(websites::overview))
        .route("/websites/sites", post(websites::add_site))
        .route("/websites/sites/select", post(websites::select_sites))
        .route("/websites/sites/{id}", axum::routing::delete(websites::delete_site))
        .route("/websites/sync", post(websites::sync_sites))
        .route("/websites/health-check", post(websites::run_health_check))
        .route("/websites/routines/setup", post(websites::setup_default_routines))
        .route("/browser/bookmarks", get(bookmarks::list).post(bookmarks::create))
        .route("/browser/bookmarks/{id}", axum::routing::delete(bookmarks::remove))
        .route("/browser/profiles", get(browser_profiles::api_list).post(browser_profiles::api_create))
        .route("/browser/profiles/{id}", patch(browser_profiles::api_update).delete(browser_profiles::api_delete))
        .route("/browser/profiles/{id}/switch", post(browser_profiles::api_switch))
        .route("/bots/{id}", patch(bot_api::update_bot).delete(bot_api::delete_bot))
        .route("/bots/{id}/messages", get(list_messages).post(bot_api::send_message))
        .route("/bots/{id}/read", post(bot_api::mark_read))
        .route("/bots/{id}/ready", post(get_ready))
        .route("/bots/{id}/messages/{message}/pin", post(pin_message))
        .route("/bots/{id}/messages/{message}/react", post(react_message))
        .route("/messages/{id}/files/{n}", get(shown::file))
        .route("/reports/{id}", get(reports::get))
        .route(
            "/me/photo",
            get(get_photo)
                .put(set_photo)
                .delete(remove_photo)
                .layer(axum::extract::DefaultBodyLimit::max(PHOTO_MAX + 1024)),
        )
        .route("/bots/{id}/approvals/{message}", post(decide_approval))
        .route("/bots/{id}/questions/{message}/skip", post(skip_question))
        .route("/bots/{id}/stop", post(bot_api::stop_bot))
        .route(
            "/bots/{id}/routines",
            get(routine_api::list_routines).post(routine_api::create_routine),
        )
        .route(
            "/routines/{id}",
            patch(routine_api::update_routine).delete(routine_api::delete_routine),
        )
        .route(
            "/bots/{id}/files",
            get(files::list)
                .post(files::upload)
                .layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route(
            "/bots/{id}/files/chunks",
            get(files::upload_status)
                .post(files::upload_chunk)
                .layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route("/bots/{id}/files/publish", post(files::publish))
        .route(
            "/bots/{id}/workspace-actions",
            post(workspace_actions::apply),
        )
        .route("/bots/{id}/files/{direction}/{file}", get(files::download).delete(files::remove))
        .route("/bots/{id}/browser-files", get(files::browser_files))
        .route("/bots/{id}/browser-files/{kind}/{name}", get(files::browser_download))
        .route("/bots/{id}/screen", get(bot_api::screen_info))
        .route("/bots/{id}/browser", post(screen_browser))
        .route("/ask", post(bot_api::ask))
        .route("/handoff", post(bot_api::handoff))
}

fn owner_request(headers: &axum::http::HeaderMap) -> Result<(), ApiError> {
    if headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|h| h.starts_with("Bearer "))
    {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "This operation requires the ZevBot owner".into(),
        ));
    }
    Ok(())
}

async fn auth(State(app): State<AppState>, req: Request, next: Next) -> Response {
    let h = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let password = PASSWORD.get().unwrap();
    if owner_auth::enabled() {
        let path = req.uri().path();
        let auth_path = path.starts_with("/api/auth/");
        let bearer = !auth_path
            && h.strip_prefix("Bearer ")
                .is_some_and(|t| same(t.as_bytes(), app.cfg.bot_token.as_bytes()));
        if !req.method().is_safe() && !bearer && !owner_auth::same_origin(req.headers()) {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({"error":"Same-origin requests are required"})),
            )
                .into_response();
        }
        let public = matches!(
            path,
            "/" | "/entry.css"
                | "/entry.js"
                // A report's frame has no session of its own; its data comes in the page itself.
                | "/report.css"
                | "/report.js"
                | "/sw.js"
                | "/manifest.webmanifest"
                | "/icon.svg"
                | "/icon-192.png"
                | "/icon-512.png"
                | "/api/auth/login"
                | "/api/auth/verify"
                | "/api/auth/check"
                | "/oauth/gmail/callback"
                | "/oauth/meta/callback"
                | "/oauth/youtube/callback"
                | "/oauth/colab/callback"
                | "/oauth/colab/start"
                | "/oauth/linkedin/callback"
                | "/oauth/tiktok/callback"
                | "/oauth/google-sites/callback"
        );
        let setup = matches!(
            path,
            "/app"
                | "/index.html"
                | "/app.js"
                | "/boot.js"
                | "/avatars.js"
                | "/workspace.js"
                | "/styles.css"
                | "/api/auth/status"
                | "/api/auth/setup"
                | "/api/auth/confirm"
                | "/api/auth/logout"
        );
        if public || bearer || owner_auth::authorized(req.headers(), !setup) {
            // A browser in use stays signed in: its session is pushed out once a day.
            let renewal = (!bearer).then(|| owner_auth::renewal(req.headers())).flatten();
            let mut response = next.run(req).await;
            if let Some(cookie) = renewal.and_then(|c| c.parse().ok()) {
                response.headers_mut().append(header::SET_COOKIE, cookie);
            }
            return response;
        }
        if path == "/app" || path == "/index.html" {
            return axum::response::Redirect::to("/").into_response();
        }
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"Login required"})),
        )
            .into_response();
    }
    if req.uri().path().starts_with("/api/auth/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let ip = http::client_ip(req.headers());
    let limiter = http::auth_rate_limiter();
    if !password.is_empty()
        && let Err(retry_after) = limiter.check(&ip)
    {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, retry_after.to_string())],
            Json(json!({"error": "Too many failed login attempts. Try again shortly.", "retryAfter": retry_after})),
        )
            .into_response();
    }
    let ok = password.is_empty() || http::may_enter(h, password, &app.cfg.bot_token);
    if ok {
        if !password.is_empty() {
            limiter.record_success(&ip);
        }
        next.run(req).await
    } else {
        if !h.is_empty() {
            limiter.record_failure(&ip);
        }
        (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Basic realm=\"ZevBot\"")],
            "Login required",
        )
            .into_response()
    }
}

async fn state(State(app): State<AppState>) -> Json<Value> {
    let bots: Vec<Value> = app.db.bots().iter().map(|b| app.bot_view(b)).collect();
    let (harness, model) = default_model(&app);
    Json(json!({
        "enforcedActions": broker::enabled(),
        "build": web_files::build(),
        "me": me(&app),
        "harnesses": if broker::enabled(){vec!["pi"]}else{adapters::installed()},
        "defaultHarness": harness,
        "defaultModel": model,
        "screensAvailable": app.screens.is_some() && screen::on_path("voxl"),
        "bots": bots,
        "sections": app.db.sections(),
    }))
}

/// The owner: their name, and their profile photo's URL when they set one.
fn me(app: &App) -> Value {
    let mut me = json!({ "name": env("USER_NAME", "You") });
    if let Ok(meta) = std::fs::metadata(photo_path(app)) {
        // The version makes a changed photo load fresh past any cache.
        let v = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis());
        me["photo"] = json!(format!("/api/me/photo?v={v}"));
    }
    me
}

// The profile photo: one small image, kept in the data folder.

const PHOTO_MAX: usize = 8 * 1024 * 1024;

fn photo_path(app: &App) -> PathBuf {
    app.cfg.data_dir.join("profile-photo")
}

/// The image type from its first bytes; only plain raster images are accepted.
fn image_type(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if b.len() > 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("image/webp")
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Some("image/gif")
    } else {
        None
    }
}

async fn get_photo(State(app): State<AppState>) -> Result<Response, ApiError> {
    let bytes = tokio::fs::read(photo_path(&app))
        .await
        .map_err(|_| not_found("Photo"))?;
    let kind = image_type(&bytes).ok_or_else(|| not_found("Photo"))?;
    Ok((
        [(header::CONTENT_TYPE, kind)],
        bytes,
    )
        .into_response())
}

async fn set_photo(State(app): State<AppState>, body: axum::body::Bytes) -> Res {
    if body.is_empty() {
        return Err(bad("Choose a photo"));
    }
    if body.len() > PHOTO_MAX {
        return Err(bad("That photo is too big (8 MB max)"));
    }
    image_type(&body).ok_or_else(|| bad("Use a PNG, JPEG, WebP or GIF photo"))?;
    let path = photo_path(&app);
    let tmp = path.with_extension("tmp");
    tokio::fs::write(&tmp, &body)
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    tokio::fs::rename(&tmp, &path)
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    app.send(json!({ "type": "me", "me": me(&app) }));
    Ok(Json(me(&app)))
}

async fn remove_photo(State(app): State<AppState>) -> Res {
    let _ = tokio::fs::remove_file(photo_path(&app)).await;
    app.send(json!({ "type": "me", "me": me(&app) }));
    Ok(Json(me(&app)))
}

/// An app's logo for the Connect apps list, fetched once from Composio's logo service and
/// kept, so the phone app (which can't draw every format from there) gets a plain image.
async fn app_logo(State(app): State<AppState>, Path(name): Path<String>) -> Result<Response, ApiError> {
    if name.is_empty() || name.len() > 64 || !name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_') {
        return Err(not_found("Logo"));
    }
    let dir = app.cfg.data_dir.join("logos");
    let path = dir.join(&name);
    let kind_path = dir.join(format!("{name}.type"));
    let reply = |kind: String, bytes: Vec<u8>| {
        (
            // The security layer's CSP (script-src 'self') keeps an SVG opened on its own inert.
            [(header::CONTENT_TYPE, kind)],
            bytes,
        )
            .into_response()
    };
    if let (Ok(bytes), Ok(kind)) = (tokio::fs::read(&path).await, tokio::fs::read_to_string(&kind_path).await) {
        return Ok(reply(kind, bytes));
    }
    let missing = || not_found("Logo");
    let res = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| missing())?
        .get(format!("https://logos.composio.dev/api/{name}"))
        .send()
        .await
        .map_err(|_| missing())?;
    if !res.status().is_success() {
        return Err(missing());
    }
    let kind = res
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
        .unwrap_or_default();
    let bytes = res.bytes().await.map_err(|_| missing())?;
    let kind = if kind.starts_with("image/") {
        kind
    } else if bytes.trim_ascii_start().starts_with(b"<") {
        "image/svg+xml".into()
    } else {
        image_type(&bytes).ok_or_else(missing)?.into()
    };
    if bytes.is_empty() || bytes.len() > 1024 * 1024 {
        return Err(missing());
    }
    if tokio::fs::create_dir_all(&dir).await.is_ok() {
        let _ = tokio::fs::write(&path, &bytes).await;
        let _ = tokio::fs::write(&kind_path, &kind).await;
    }
    Ok(reply(kind, bytes.to_vec()))
}

fn default_model(app: &App) -> (String, Option<String>) {
    app.db
        .default_model()
        .unwrap_or_else(|| (app.cfg.default_harness.clone(), None))
}

async fn set_default_model(State(app): State<AppState>, Json(v): Json<Value>) -> Res {
    let p = bot_patch(&v)?;
    let harness = p.harness.ok_or_else(|| bad("Harness is required"))?;
    let model = p.model.flatten();
    if broker::enabled() && model.is_none() {
        return Err(bad("Select a connected model for the default"));
    }
    if let Some(id) = &model {
        let models = available_models(&app, &harness).await;
        if !models.iter().any(|m| &m.id == id) {
            return Err(bad("Choose a model offered by this harness"));
        }
    }
    app.db
        .set_default_model(&harness, model.as_deref())
        .map_err(|_| {
            ApiError(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not save defaults".into(),
            )
        })?;
    Ok(Json(json!({ "harness": harness, "model": model })))
}

/// Models and reasoning efforts the harness offers on this server.
async fn list_models(State(app): State<AppState>, Path(name): Path<String>) -> Res {
    if adapters::get(&name).is_none() {
        return Err(not_found("Harness"));
    }
    let list = available_models(&app, &name).await;
    Ok(Json(json!(list)))
}

async fn available_models(app: &App, name: &str) -> Vec<adapters::ModelOption> {
    if broker::enabled() {
        // The broker runs every bot, whatever program it was made for: all connected models fit.
        return ai::models(&app.cfg.data_dir);
    }
    let harness = name.to_owned();
    let mut models = if broker::enabled() {
        Vec::new()
    } else {
        tokio::task::spawn_blocking(move || adapters::models(&harness))
            .await
            .unwrap_or_default()
    };
    if name == "pi"
        && let Some(provider) = adapters::provider::current(&app.cfg.data_dir)
        && let Some(ids) = provider["models"].as_array()
    {
        models.extend(
            ids.iter()
                .filter_map(Value::as_str)
                .map(|id| adapters::ModelOption {
                    id: format!("{}/{id}", adapters::provider::PROVIDER_ID),
                    label: format!("{id} (Custom API)"),
                    efforts: Vec::new(),
                    aliases: Vec::new(),
                }),
        );
    }
    models
}

async fn get_provider(State(app): State<AppState>) -> Json<Value> {
    let mut provider = adapters::provider::current(&app.cfg.data_dir).unwrap_or(Value::Null);
    if provider.is_object() {
        provider["usage"] = app.db.provider_usage();
    }
    Json(provider)
}

async fn set_provider(
    State(app): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(value): Json<Value>,
) -> Res {
    owner_request(&headers)?;
    let endpoint = value["baseUrl"]
        .as_str()
        .ok_or_else(|| bad("API base URL is required"))?;
    let saved = adapters::provider::configure(&app.cfg.data_dir, endpoint)
        .await
        .map_err(bad)?;
    ai::adopt_legacy_catalog(&app.cfg.data_dir)
        .await
        .map_err(bad)?;
    Ok(Json(saved))
}

async fn harness_usage(Path(name): Path<String>) -> Res {
    adapters::usage(&name).await.map(Json).ok_or_else(|| {
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "This harness did not provide usage limits.".into(),
        )
    })
}

/// Creates the bot a request describes, with its files.
pub(crate) fn new_bot(app: &AppState, v: &Value) -> Res<db::Bot> {
    let p = bot_patch(v)?;
    let name = p.name.ok_or_else(|| bad("Name is required"))?;
    let (default_harness, default_model) = default_model(app);
    let harness = p.harness.unwrap_or_else(|| default_harness.clone());
    let model = p.model.unwrap_or_else(|| {
        (harness == default_harness)
            .then_some(default_model)
            .flatten()
    });
    let bot = app.db.create_bot(
        &name,
        p.color.as_deref().unwrap_or(pick(&COLORS)),
        p.shape.as_deref().unwrap_or(pick(&SHAPES[..8])),
        &harness,
        model.as_deref(),
        false,
    );
    app.init_bot_files(&bot);
    Ok(bot)
}

async fn create_bot(
    State(app): State<AppState>,
    Json(mut v): Json<Value>,
) -> Res<(StatusCode, Json<Value>)> {
    let template = templates::chosen(&v).map_err(bad)?;
    if let Some(t) = template {
        for (key, value) in [("name", t.name), ("color", t.color), ("shape", t.shape)] {
            if v[key].as_str().is_none_or(|s| s.trim().is_empty()) {
                v[key] = json!(value);
            }
        }
    }
    let bot = new_bot(&app, &v)?;
    if let Some(t) = template
        && let Err(e) = templates::apply(&app, &bot, t)
    {
        app.db.delete_bot(&bot.id);
        return Err(ApiError(StatusCode::INTERNAL_SERVER_ERROR, e));
    }
    app.push_bot(&bot.id);
    Ok((StatusCode::CREATED, Json(app.bot_view(&bot))))
}

async fn create_section(State(app): State<AppState>, Json(v): Json<Value>) -> Res {
    let name = v["name"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty() && name.chars().count() <= 60)
        .ok_or_else(|| bad("Enter a section name up to 60 characters"))?;
    let section = app.db.create_section(name).map_err(|_| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not create section".into(),
        )
    })?;
    app.send(json!({"type": "section", "section": section}));
    Ok(Json(section))
}

fn permissions(app: &App) -> Value {
    json!({
        "fileSharing": app.db.permission("file_approval_policy", "ask"),
        "fileReplace": app.db.permission(runner::Action::Replace.key(), "ask"),
        "fileDelete": app.db.permission(runner::Action::Delete.key(), "ask"),
        "codexShell": app.db.permission("codex_shell_policy", "current"),
        "commands": app.db.permission(runner::Action::Command.key(), "ask"),
        "apps": app.db.permission(runner::Action::App.key(), "ask"),
        "browser": app.db.permission(runner::Action::Browser.key(), "ask"),
        "savedLogins": app.db.permission(runner::Action::Login.key(), "ask"),
        "server": app.db.permission(runner::Action::Server.key(), "ask"),
        "database": app.db.permission(runner::Action::Database.key(), "ask"),
        "enforced": broker::enabled(),
    })
}

async fn get_permissions(State(app): State<AppState>, headers: axum::http::HeaderMap) -> Res {
    owner_request(&headers)?;
    Ok(Json(permissions(&app)))
}

async fn set_permissions(
    State(app): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(body): Json<Value>,
) -> Res {
    owner_request(&headers)?;
    let fields = body
        .as_object()
        .filter(|fields| fields.len() == 1)
        .ok_or_else(|| bad("Choose one permission to change"))?;
    let (field, value) = fields.iter().next().unwrap();
    let value = value
        .as_str()
        .ok_or_else(|| bad("Choose a supported permission"))?;
    let key = match (field.as_str(), value) {
        ("fileSharing", "ask" | "allow" | "deny") => runner::Action::Share.key(),
        ("fileReplace", "ask" | "allow" | "deny") => runner::Action::Replace.key(),
        ("fileDelete", "ask" | "allow" | "deny") => runner::Action::Delete.key(),
        ("commands", "ask" | "allow" | "deny") => runner::Action::Command.key(),
        ("apps", "ask" | "allow" | "deny") => runner::Action::App.key(),
        ("browser", "ask" | "allow" | "deny") => runner::Action::Browser.key(),
        ("savedLogins", "ask" | "allow" | "deny") => runner::Action::Login.key(),
        ("database", "ask" | "allow" | "deny") => runner::Action::Database.key(),
        ("server", "ask" | "allow" | "deny") => runner::Action::Server.key(),
        ("codexShell", "current" | "read-only") => "codex_shell_policy",
        _ => return Err(bad("Choose a supported permission")),
    };
    app.db.set_permission(key, value).map_err(|_| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not save permission".into(),
        )
    })?;
    Ok(Json(permissions(&app)))
}

async fn decide_approval(
    State(app): State<AppState>,
    Path((bot, message)): Path<(String, i64)>,
    headers: axum::http::HeaderMap,
    Json(body): Json<Value>,
) -> Res {
    owner_request(&headers)?;
    let allow = body["allow"]
        .as_bool()
        .ok_or_else(|| bad("Choose allow or deny"))?;
    let remember = allow && body["remember"] == true;
    if !app.decide_approval(&bot, message, allow, remember)? {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "This approval is no longer pending".into(),
        ));
    }
    Ok(Json(json!({"ok": true})))
}

/// Pins a message to the top of its chat, or unpins it.
async fn pin_message(
    State(app): State<AppState>,
    Path((bot, id)): Path<(String, i64)>,
    Json(v): Json<Value>,
) -> Res {
    need_bot(&app, &bot)?;
    let pinned = v["pinned"].as_bool().ok_or_else(|| bad("pinned is required"))?;
    let m = app
        .db
        .set_message_pinned(&bot, id, pinned)
        .ok_or_else(|| not_found("Message"))?;
    let m = shown::dress(&app, m);
    app.send(json!({ "type": "message", "message": m }));
    Ok(Json(json!(m)))
}

/// Puts the owner's emoji on a message, or takes it off (null).
async fn react_message(
    State(app): State<AppState>,
    Path((bot, id)): Path<(String, i64)>,
    Json(v): Json<Value>,
) -> Res {
    need_bot(&app, &bot)?;
    let reaction = v["reaction"].as_str().map(str::trim).filter(|r| !r.is_empty());
    if reaction.is_some_and(|r| r.len() > 32 || r.is_ascii()) {
        return Err(bad("reaction must be one emoji"));
    }
    let m = app
        .db
        .set_message_reaction(&bot, id, reaction)
        .ok_or_else(|| not_found("Message"))?;
    let m = shown::dress(&app, m);
    app.send(json!({ "type": "message", "message": m }));
    Ok(Json(json!(m)))
}

/// The owner started to write to this bot: its model gets ready, so the reply comes sooner.
async fn get_ready(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    need_bot(&app, &id)?;
    if app.talks(&id)
        && let Some(bot) = app.db.bot(&id)
    {
        tokio::spawn(async move { broker::prepare_talk(&app, &bot).await });
    }
    Ok(Json(json!({"ok":true})))
}

async fn list_messages(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    need_bot(&app, &id)?;
    let list: Vec<db::Message> = chat_messages(app.db.messages(&id, 200)).into_iter().map(|m| shown::dress(&app, m)).collect();
    Ok(Json(json!(list)))
}

/// What the chat shows: plain messages. Plan records are the agent's own notes, never a card.
fn chat_messages(list: Vec<db::Message>) -> Vec<db::Message> {
    list.into_iter().filter(|m| !matches!(m.role.as_str(), "plan" | "resume")).collect()
}

async fn skip_question(
    State(app): State<AppState>,
    Path((bot, id)): Path<(String, i64)>,
    headers: axum::http::HeaderMap,
) -> Res {
    owner_request(&headers)?;
    app.skip_question(&bot, id)?;
    Ok(Json(json!({"ok":true})))
}

#[derive(serde::Deserialize)]
struct BrowserAction {
    action: String,
    #[serde(default)]
    url: String,
    index: Option<u64>,
}

/// The owner's tabs and address bar over a bot's screen; works while the bot rests, too.
async fn screen_browser(State(app): State<AppState>, Path(id): Path<String>, Json(v): Json<BrowserAction>) -> Res {
    need_bot(&app, &id)?;
    let bot = team::browser_owner(&app, &id);
    if v.action == "field" {
        return broker::owner_field(&app, &bot).await.map(Json).map_err(|e| bad(&e));
    }
    broker::owner_browser(&app, &bot, &v.action, &v.url, v.index).await.map(Json).map_err(|e| bad(&e))
}

// Work handed between bots

#[derive(serde::Deserialize)]
struct DelegationQuery {
    from: Option<String>,
}

async fn list_delegations(State(app): State<AppState>, Query(q): Query<DelegationQuery>) -> Res {
    Ok(Json(json!(delegation::list(&app, q.from.as_deref(), 40))))
}

// Sub-agents and other running work (ADR 0043)

#[derive(serde::Deserialize)]
struct AgentQuery {
    bot: Option<String>,
}

async fn list_agents(State(app): State<AppState>, Query(q): Query<AgentQuery>) -> Res {
    let recent = q.bot.as_deref().map(|b| agents::recent(&app, b, 10)).unwrap_or_default();
    Ok(Json(json!({"running": agents::board(&app, q.bot.as_deref()), "recent": recent, "enabled": agents::enabled()})))
}

async fn stop_agent(State(app): State<AppState>, Path(id): Path<String>) -> Res {
    let stopped = match id.strip_prefix("main-") {
        Some(bot) => app.stop_main(bot),
        None => app.stop_job(&id, None),
    };
    if !stopped {
        return Err(bad("That sub-agent is not running"));
    }
    Ok(Json(json!({"stopped": id})))
}

// Media generation provider (Settings -> Media, ADR 0031)

fn media_view(app: &App) -> Value {
    json!({
        "provider": app.db.media_provider(),
        "geminiMedia": app.db.gemini_media(),
        "options": db::MEDIA_PROVIDERS.iter().map(|(id, label, description)| json!({"id": id, "label": label, "description": description})).collect::<Vec<_>>(),
    })
}

async fn get_media(State(app): State<AppState>) -> Json<Value> {
    Json(media_view(&app))
}

async fn set_media(
    State(app): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(v): Json<Value>,
) -> Res {
    owner_request(&headers)?;
    if let Some(on) = v["geminiMedia"].as_bool() {
        app.db.set_gemini_media(on).map_err(bad)?;
    } else {
        let id = v["provider"].as_str().ok_or_else(|| bad("provider is required"))?;
        app.db.set_media_provider(id).map_err(bad)?;
    }
    Ok(Json(media_view(&app)))
}

// Durable jobs (queue.rs)

#[derive(serde::Deserialize)]
struct JobsQuery {
    status: Option<String>,
    limit: Option<i64>,
}

async fn list_jobs(State(app): State<AppState>, Query(q): Query<JobsQuery>) -> Res {
    let jobs = queue::list(&app.db.conn(), q.status.as_deref(), q.limit.unwrap_or(50))
        .map_err(|e| bad(e.to_string()))?;
    Ok(Json(json!(jobs)))
}

/// Queues a job of a kind the owner may start by hand (today only the queue health check).
async fn add_job(State(app): State<AppState>, headers: axum::http::HeaderMap, Json(v): Json<Value>) -> Res<(StatusCode, Json<Value>)> {
    owner_request(&headers)?;
    let kind = v["kind"].as_str().ok_or_else(|| bad("kind is required"))?;
    if !queue::OWNER_KINDS.contains(&kind) {
        return Err(bad(format!("Unknown job kind {kind}")));
    }
    let job = queue::enqueue(&app.db.conn(), kind, &v["payload"], v["maxAttempts"].as_i64().unwrap_or(3), v["runAfter"].as_i64())
        .map_err(|e| bad(e.to_string()))?;
    Ok((StatusCode::CREATED, Json(json!(job))))
}

async fn cancel_job(State(app): State<AppState>, headers: axum::http::HeaderMap, Path(id): Path<String>) -> Res {
    owner_request(&headers)?;
    let c = app.db.conn();
    queue::get(&c, &id).map_err(|e| bad(e.to_string()))?.ok_or_else(|| not_found("Job"))?;
    let changed = queue::cancel(&c, &id).map_err(|e| bad(e.to_string()))?;
    Ok(Json(json!({ "ok": changed, "job": queue::get(&c, &id).ok().flatten() })))
}

async fn retry_job(State(app): State<AppState>, headers: axum::http::HeaderMap, Path(id): Path<String>) -> Res {
    owner_request(&headers)?;
    let c = app.db.conn();
    queue::get(&c, &id).map_err(|e| bad(e.to_string()))?.ok_or_else(|| not_found("Job"))?;
    let changed = queue::retry(&c, &id).map_err(|e| bad(e.to_string()))?;
    Ok(Json(json!({ "ok": changed, "job": queue::get(&c, &id).ok().flatten() })))
}

#[cfg(all(test, target_os = "linux"))]
mod runtime_tests {
    fn named_threads() -> usize {
        std::fs::read_dir("/proc/self/task")
            .unwrap()
            .filter_map(|t| std::fs::read_to_string(t.ok()?.path().join("comm")).ok())
            .filter(|c| c.trim() == "zev-rt")
            .count()
    }

    #[test]
    fn warm_blocking_threads_outlive_the_default_keep_alive() {
        let rt = super::runtime();
        let workers = rt.metrics().num_workers();
        let warm = named_threads();
        assert!(warm >= workers + 1, "warm blocking threads: {warm} for {workers} workers");
        // Tokio's default keep-alive is 10 s: past it, the warm threads are still there.
        std::thread::sleep(std::time::Duration::from_secs(11));
        assert_eq!(named_threads(), warm);
        assert_eq!(rt.block_on(async { tokio::task::spawn_blocking(|| 7).await.unwrap() }), 7);
    }
}

#[cfg(test)]
mod photo_tests {
    #[test]
    fn only_plain_images_are_taken_as_a_profile_photo() {
        assert_eq!(super::image_type(b"\x89PNG\r\n\x1a\n...."), Some("image/png"));
        assert_eq!(super::image_type(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(super::image_type(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(super::image_type(b"GIF89a.."), Some("image/gif"));
        assert_eq!(super::image_type(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"), None);
        assert_eq!(super::image_type(b""), None);
    }
}

#[cfg(test)]
mod static_asset_tests {
    #[test]
    fn serves_avatars_js_asset() {
        let js = include_str!("../../web/avatars.js");
        assert!(js.contains("ZevAvatars"), "avatars.js must define ZevAvatars");
        assert!(js.contains("SHAPES"), "avatars.js must define SHAPES");
    }
}
