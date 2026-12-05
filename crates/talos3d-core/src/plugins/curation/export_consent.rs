//! Native product host: failure-report export is on by default, with a visible,
//! persisted opt-out (owner decision 2026-12-05, agreement section 14).
//!
//! What this module decides is only the *identifier-only* export switch. The
//! default derives `export_enabled` from three facts: the user has not opted
//! out, a service URL is known and an account credential exists. It never
//! enables prose/private-evidence export (`knowledge_export_enabled`), which
//! needs its own explicit host permission. Opting out or signing out stops
//! export; local records are never deleted, and the outbox's credential binding
//! keeps another account's reports from ever being sent.
use super::{
    outbox_flush::FlushInputs,
    outbox_storage::{FileBlobStore, IncidentBlobStore},
    reporting::{credential_ready, ExportSetting, HarnessIncidentPolicy},
    CurationConnection,
};
use crate::plugins::{
    agent_skills::AgentCorpusConnection,
    command_registry::{CommandCategory, CommandDescriptor, CommandRegistryAppExt, CommandResult},
    egui_chrome::MenuGroupAppExt,
};
use bevy::{prelude::*, time::common_conditions::on_real_timer};
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

/// One-sentence privacy notice shown beside the opt-out.
pub const PRIVACY_NOTICE: &str = "To help improve Talos3D, minimized public failure identifiers are shared when something does not work; your model content and private evidence are never sent, and you can turn this off at any time.";
const PREFERENCE_SCHEMA: &str = "talos3d.export-preference.v1";
const PREFERENCE_LIMIT: usize = 4096;
const COMMAND_ID: &str = "talos3d.privacy_sharing";
const FLUSH_INTERVAL: Duration = Duration::from_secs(30);
static IN_FLIGHT: AtomicBool = AtomicBool::new(false);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PreferenceFile {
    schema: String,
    opted_out: bool,
}

/// The user's persisted choice. Sharing is on until they opt out.
#[derive(Resource, Debug, Clone)]
pub struct ExportPreference {
    opted_out: bool,
    path: Option<PathBuf>,
    /// Set when the choice could not be saved; it then lasts only this session.
    pub save_error: Option<String>,
}

impl ExportPreference {
    /// Load from `path`. A missing file means the default (sharing on). An
    /// unreadable or corrupt file fails closed: the user is treated as opted
    /// out rather than guessing their choice.
    #[must_use]
    pub fn load(path: Option<PathBuf>, io: &dyn IncidentBlobStore) -> Self {
        let opted_out = match path.as_deref().map(|p| io.read(p, PREFERENCE_LIMIT)) {
            None | Some(Ok(None)) => false,
            Some(Ok(Some(bytes))) => serde_json::from_slice::<PreferenceFile>(&bytes)
                .ok()
                .filter(|f| f.schema == PREFERENCE_SCHEMA && bytes.len() <= PREFERENCE_LIMIT)
                .is_none_or(|f| f.opted_out),
            Some(Err(_)) => true,
        };
        Self {
            opted_out,
            path,
            save_error: None,
        }
    }

    /// True when the user turned sharing off.
    #[must_use]
    pub const fn opted_out(&self) -> bool {
        self.opted_out
    }

    /// The setting this choice implies.
    #[must_use]
    pub const fn setting(&self) -> ExportSetting {
        if self.opted_out {
            ExportSetting::OptedOut
        } else {
            ExportSetting::OnByDefault
        }
    }

    /// Record and persist the choice. The in-memory choice always applies, even
    /// if saving fails, so an opt-out can never be lost to an I/O error.
    pub fn set_opted_out(&mut self, opted_out: bool, io: &dyn IncidentBlobStore) {
        self.opted_out = opted_out;
        self.save_error = None;
        let Some(path) = &self.path else { return };
        let bytes = serde_json::to_vec(&PreferenceFile {
            schema: PREFERENCE_SCHEMA.into(),
            opted_out,
        })
        .unwrap_or_default();
        let saved = path
            .parent()
            .map_or(Ok(()), |dir| io.ensure_collection(&dir.join("x")))
            .and_then(|()| io.write(path, &bytes));
        if let Err(error) = saved {
            self.save_error = Some(error);
        }
    }
}

/// Per-user private state directory, `TALOS3D_STATE_DIR` first.
fn state_dir() -> Option<PathBuf> {
    use etcetera::AppStrategy;
    let dir = std::env::var_os("TALOS3D_STATE_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            etcetera::choose_app_strategy(etcetera::AppStrategyArgs {
                top_level_domain: "com".to_owned(),
                author: "appverket".to_owned(),
                app_name: "talos3d".to_owned(),
            })
            .ok()
            .map(|s| s.data_dir())
        })?;
    dir.is_absolute().then_some(dir)
}

/// `{base}/corpus` -> `{base}/curation`: both belong to the same service.
fn curation_url(corpus_url: &str) -> String {
    corpus_url
        .trim_end_matches('/')
        .strip_suffix("/corpus")
        .map_or_else(String::new, |base| format!("{base}/curation"))
}

/// Derive the connection and effective policy from the user's choice and the
/// signed-in credential. Inert for hosts that configure export explicitly.
pub fn sync_export_policy(world: &mut World) {
    let Some(current) = world.get_resource::<HarnessIncidentPolicy>().cloned() else {
        return;
    };
    if current.export_setting == ExportSetting::HostControlled {
        return;
    }
    let Some(setting) = world
        .get_resource::<ExportPreference>()
        .map(ExportPreference::setting)
    else {
        return;
    };
    let corpus = world
        .get_resource::<AgentCorpusConnection>()
        .cloned()
        .unwrap_or_default();
    let mut connection = world
        .get_resource::<CurationConnection>()
        .cloned()
        .unwrap_or_default();
    let desired = curation_url(&corpus.base_url);
    if connection.base_url != desired {
        connection.base_url = desired;
        connection.trusted_public_keys = corpus.trusted_public_keys.clone();
        world.insert_resource(connection.clone());
    }
    let mut next = current.clone();
    next.apply_export_setting(setting, credential_ready(&connection, &corpus));
    let changed = next.export_enabled != current.export_enabled
        || next.knowledge_export_enabled != current.knowledge_export_enabled
        || next.export_setting != current.export_setting;
    if changed {
        world.insert_resource(next);
    }
}

/// Retry delivery of pending reports. Runs off the frame on its own thread.
fn flush_native_outbox(world: &mut World) {
    // Explicitly configured hosts keep their own delivery behavior.
    let product_default = world
        .get_resource::<HarnessIncidentPolicy>()
        .is_some_and(|p| p.export_setting != ExportSetting::HostControlled);
    if !product_default || IN_FLIGHT.load(Ordering::SeqCst) {
        return;
    }
    let Some(inputs) = FlushInputs::from_world(world) else {
        return;
    };
    IN_FLIGHT.store(true, Ordering::SeqCst);
    std::thread::spawn(move || {
        if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            runtime.block_on(inputs.deliver());
        }
        IN_FLIGHT.store(false, Ordering::SeqCst);
    });
}

/// Visibility of the privacy dialog.
#[derive(Resource, Default)]
struct PrivacyDialog {
    open: bool,
}

/// Plain-language state line for the dialog.
fn status_line(setting: ExportSetting, ready: bool) -> &'static str {
    match (setting, ready) {
        (ExportSetting::OptedOut, _) => "Sharing is off. Failure reports stay on this computer.",
        (_, true) => "Sharing is on.",
        (_, false) => {
            "Sharing is on once you are signed in; until then reports stay on this computer."
        }
    }
}

fn open_dialog(world: &mut World, _: &serde_json::Value) -> Result<CommandResult, String> {
    world.resource_mut::<PrivacyDialog>().open = true;
    Ok(CommandResult::empty())
}

fn privacy_dialog(
    mut contexts: EguiContexts,
    mut dialog: ResMut<PrivacyDialog>,
    mut preference: ResMut<ExportPreference>,
    policy: Option<Res<HarnessIncidentPolicy>>,
    connection: Option<Res<CurationConnection>>,
    corpus: Option<Res<AgentCorpusConnection>>,
) {
    if !dialog.open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else { return };
    let ready = connection
        .zip(corpus)
        .is_some_and(|(c, k)| credential_ready(&c, &k));
    let mut open = true;
    egui::Window::new("Privacy and sharing")
        .open(&mut open)
        .collapsible(false)
        .default_width(380.0)
        .show(ctx, |ui| {
            ui.label(PRIVACY_NOTICE);
            let mut share = !preference.opted_out();
            if ui
                .checkbox(&mut share, "Share minimized failure reports")
                .changed()
            {
                preference.set_opted_out(!share, &FileBlobStore);
            }
            let setting = policy
                .as_ref()
                .map_or(preference.setting(), |p| p.export_setting);
            ui.label(status_line(setting, ready));
            if let Some(error) = &preference.save_error {
                ui.colored_label(
                    egui::Color32::LIGHT_RED,
                    format!(
                        "Your choice could not be saved and applies to this session only: {error}"
                    ),
                );
            }
        });
    dialog.open = open;
}

/// Adds export-by-default, the persisted opt-out and the privacy dialog.
#[derive(Default)]
pub struct ExportConsentPlugin {
    /// Override the private state directory (tests); otherwise per-user data dir.
    pub state_dir: Option<PathBuf>,
}

impl Plugin for ExportConsentPlugin {
    fn build(&self, app: &mut App) {
        let dir = self.state_dir.clone().or_else(state_dir);
        let preference = ExportPreference::load(
            dir.as_ref().map(|d| d.join("export-preference.json")),
            &FileBlobStore,
        );
        if !app.world().contains_resource::<HarnessIncidentPolicy>() {
            app.insert_resource(HarnessIncidentPolicy {
                pending_path: dir
                    .as_deref()
                    .map(Path::to_path_buf)
                    .map(|d| d.join("pending-incidents.json")),
                export_setting: preference.setting(),
                ..default()
            });
        }
        app.insert_resource(preference)
            .init_resource::<PrivacyDialog>()
            .register_command(
                CommandDescriptor {
                    id: COMMAND_ID.into(),
                    label: "Privacy and sharing…".into(),
                    description: "Choose whether minimized failure reports are shared to help improve Talos3D".into(),
                    category: CommandCategory::File,
                    parameters: None,
                    default_shortcut: None,
                    icon: None,
                    hint: None,
                    requires_selection: false,
                    show_in_menu: true,
                    version: 1,
                    activates_tool: None,
                    capability_id: None,
                },
                open_dialog,
            )
            .register_menu_group(CommandCategory::File, "Privacy", [COMMAND_ID])
            .add_systems(
                Update,
                (
                    sync_export_policy.run_if(on_real_timer(Duration::from_secs(1))),
                    flush_native_outbox.run_if(on_real_timer(FLUSH_INTERVAL)),
                ),
            )
            .add_systems(EguiPrimaryContextPass, privacy_dialog);
    }
}

#[cfg(all(test, feature = "model-api"))]
mod tests {
    use super::*;
    use crate::plugins::curation::{
        outbox_storage::{KvBlobStore, MemoryKv},
        reporting::{
            HarnessIncidentStore, KnowledgeRequest, ObservationKind, ReportHarnessIncident,
        },
        RemedyKey,
    };
    use serde_json::{json, Value};
    use std::sync::{Arc, Mutex};

    fn corpus(url: &str, token: Option<&str>) -> AgentCorpusConnection {
        AgentCorpusConnection {
            base_url: format!("{url}/v1/corpus"),
            bearer_token: token.map(str::to_owned),
            ..Default::default()
        }
    }

    fn product_world(preference: ExportPreference, corpus: AgentCorpusConnection) -> World {
        let mut world = World::new();
        world.insert_resource(HarnessIncidentPolicy {
            export_setting: preference.setting(),
            // Hostile starting values: the default must never keep prose export.
            knowledge_export_enabled: true,
            ..Default::default()
        });
        world.insert_resource(preference);
        world.insert_resource(corpus);
        world
    }

    fn effective(world: &World) -> HarnessIncidentPolicy {
        world.resource::<HarnessIncidentPolicy>().clone()
    }

    fn io() -> KvBlobStore<MemoryKv> {
        KvBlobStore::new(MemoryKv::default())
    }

    #[test]
    fn notice_names_what_is_sent_what_is_not_and_the_opt_out() {
        for needle in [
            "minimized public failure identifiers",
            "never sent",
            "private evidence",
            "turn this off",
        ] {
            assert!(PRIVACY_NOTICE.contains(needle), "{needle}");
        }
    }

    #[test]
    fn preference_defaults_on_persists_the_opt_out_and_fails_closed() {
        let store = io();
        let path = PathBuf::from("/private/export-preference.json");
        let mut pref = ExportPreference::load(Some(path.clone()), &store);
        assert!(!pref.opted_out());
        assert_eq!(pref.setting(), ExportSetting::OnByDefault);
        pref.set_opted_out(true, &store);
        assert!(pref.save_error.is_none());
        let reloaded = ExportPreference::load(Some(path.clone()), &store);
        assert_eq!(reloaded.setting(), ExportSetting::OptedOut);
        let mut again = reloaded;
        again.set_opted_out(false, &store);
        assert!(!ExportPreference::load(Some(path.clone()), &store).opted_out());
        // A corrupt or foreign file never silently re-enables sharing.
        store.write(&path, b"{not json").unwrap();
        assert!(ExportPreference::load(Some(path.clone()), &store).opted_out());
        store
            .write(&path, br#"{"schema":"other","opted_out":false}"#)
            .unwrap();
        assert!(ExportPreference::load(Some(path), &store).opted_out());
    }

    #[test]
    fn an_opt_out_survives_a_failed_save() {
        #[derive(Debug)]
        struct Broken;
        impl IncidentBlobStore for Broken {
            fn read(&self, _: &Path, _: usize) -> Result<Option<Vec<u8>>, String> {
                Ok(None)
            }
            fn write(&self, _: &Path, _: &[u8]) -> Result<(), String> {
                Err("disk full".into())
            }
        }
        let mut pref = ExportPreference::load(Some("/p/x.json".into()), &Broken);
        pref.set_opted_out(true, &Broken);
        assert!(pref.opted_out());
        assert_eq!(pref.save_error.as_deref(), Some("disk full"));
    }

    #[test]
    fn export_defaults_on_only_with_credential_and_service() {
        let off = ExportPreference::load(None, &io());
        // Signed in: on by default; the service URL is derived from the corpus URL.
        let mut world = product_world(off.clone(), corpus("https://svc.test", Some("t")));
        sync_export_policy(&mut world);
        let policy = effective(&world);
        assert!(policy.export_enabled);
        assert!(
            !policy.knowledge_export_enabled,
            "private evidence is never enabled by default"
        );
        assert_eq!(
            world.resource::<CurationConnection>().base_url,
            "https://svc.test/v1/curation"
        );
        // No credential or an empty one: nothing exports.
        for token in [None, Some("")] {
            let mut world = product_world(off.clone(), corpus("https://svc.test", token));
            sync_export_policy(&mut world);
            assert!(!effective(&world).export_enabled);
        }
        // No service URL: nothing exports.
        let mut world = product_world(
            off,
            AgentCorpusConnection {
                bearer_token: Some("t".into()),
                ..Default::default()
            },
        );
        sync_export_policy(&mut world);
        assert!(!effective(&world).export_enabled);
    }

    #[test]
    fn sign_out_and_opt_out_stop_export_and_signing_back_in_resumes_it() {
        let mut world = product_world(
            ExportPreference::load(None, &io()),
            corpus("https://svc.test", Some("t")),
        );
        sync_export_policy(&mut world);
        assert!(effective(&world).export_enabled);
        world.resource_mut::<AgentCorpusConnection>().bearer_token = None; // sign-out
        sync_export_policy(&mut world);
        assert!(!effective(&world).export_enabled);
        world.resource_mut::<AgentCorpusConnection>().bearer_token = Some("t".into());
        sync_export_policy(&mut world);
        assert!(effective(&world).export_enabled);
        world
            .resource_mut::<ExportPreference>()
            .set_opted_out(true, &io());
        sync_export_policy(&mut world);
        let policy = effective(&world);
        assert!(!policy.export_enabled);
        assert_eq!(policy.export_setting, ExportSetting::OptedOut);
    }

    #[test]
    fn explicitly_configured_hosts_are_left_alone() {
        let mut world = World::new();
        world.insert_resource(HarnessIncidentPolicy {
            export_enabled: true,
            ..Default::default()
        });
        world.insert_resource(ExportPreference::load(None, &io()));
        world.insert_resource(corpus("https://svc.test", None));
        sync_export_policy(&mut world);
        assert!(effective(&world).export_enabled);
        assert_eq!(
            effective(&world).export_setting,
            ExportSetting::HostControlled
        );
        assert!(world.get_resource::<CurationConnection>().is_none());
    }

    #[test]
    fn report_reflects_default_and_opt_out_truthfully() {
        let mut policy = HarnessIncidentPolicy::default();
        assert_eq!(policy.export_report(false)["on_by_default"], false);
        policy.apply_export_setting(ExportSetting::OnByDefault, false);
        let waiting = policy.export_report(false);
        assert_eq!(
            (&waiting["on_by_default"], &waiting["enabled"]),
            (&json!(true), &json!(false))
        );
        policy.apply_export_setting(ExportSetting::OnByDefault, true);
        assert_eq!(policy.export_report(true)["enabled"], true);
        policy.apply_export_setting(ExportSetting::OptedOut, true);
        let out = policy.export_report(true);
        assert_eq!(
            (&out["opted_out"], &out["on_by_default"], &out["enabled"]),
            (&json!(true), &json!(false), &json!(false))
        );
        assert_eq!(out["scope"], "minimized public failure identifiers only");
    }

    fn incident(event: Option<String>, prose: bool) -> ReportHarnessIncident {
        ReportHarnessIncident {
            event_id: event,
            kind: ObservationKind::CorpusGap,
            applicability: RemedyKey {
                gap_kind: Some("missing_path".into()),
                ..Default::default()
            },
            failure_code: "no_curated_path".into(),
            app_revision: "test-build-1".into(),
            knowledge_request: prose.then(|| KnowledgeRequest {
                topic: "roof".into(),
                question: "private question about the customer house".into(),
            }),
        }
    }

    /// End to end through the real outbox and a loopback intake.
    #[tokio::test]
    async fn default_export_delivers_identifiers_only_and_honours_every_stop() {
        let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
        let sink = seen.clone();
        let app = axum::Router::new().route(
            "/v1/curation/incidents",
            axum::routing::post(move |axum::Json(value): axum::Json<Value>| {
                let sink = sink.clone();
                async move {
                    sink.lock().unwrap().push(value);
                    axum::Json(json!({"incident_id": uuid::Uuid::new_v4().to_string()}))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let connection = CurationConnection {
            base_url: format!("{url}/v1/curation"),
            ..Default::default()
        };
        let store = HarnessIncidentStore::with_backend(Arc::new(io()));
        let mut policy = HarnessIncidentPolicy {
            pending_path: Some("/private/pending.json".into()),
            ..Default::default()
        };
        let account_a = corpus(&url, Some("credential-a"));

        // Recorded while sharing is on by default, delivered with the credential.
        policy.apply_export_setting(
            ExportSetting::OnByDefault,
            credential_ready(&connection, &account_a),
        );
        let receipt = store
            .report(
                incident(None, false),
                &policy,
                &connection,
                account_a.bearer_token.as_deref(),
            )
            .unwrap();
        let notified = store
            .notify_curator(receipt, &policy, &connection, &account_a)
            .await;
        assert_eq!(notified["notification_status"], "submitted");
        assert_eq!(notified["export"]["on_by_default"], true);
        assert_eq!(notified["export"]["opted_out"], false);
        assert_eq!(notified["export"]["enabled"], true);
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert!(seen.lock().unwrap()[0].get("knowledge_request").is_none());

        // Private evidence is not exported under the default: held back locally.
        let private = store
            .report(
                incident(None, true),
                &policy,
                &connection,
                account_a.bearer_token.as_deref(),
            )
            .unwrap();
        let held = store
            .notify_curator(private.clone(), &policy, &connection, &account_a)
            .await;
        assert_eq!(held["notification_status"], "local_only");
        assert_eq!(seen.lock().unwrap().len(), 1);

        // Opt-out: reports are still recorded locally, nothing leaves, status says so.
        policy.apply_export_setting(ExportSetting::OptedOut, true);
        let kept = store
            .report(
                incident(None, false),
                &policy,
                &connection,
                account_a.bearer_token.as_deref(),
            )
            .unwrap();
        let out = store
            .notify_curator(kept.clone(), &policy, &connection, &account_a)
            .await;
        assert_eq!(out["recorded_locally"], true);
        assert_eq!(out["notification_status"], "local_only");
        assert_eq!(out["export"]["opted_out"], true);
        assert_eq!(out["export"]["enabled"], false);
        assert_eq!(seen.lock().unwrap().len(), 1);

        // Sign-out (no credential): still recorded, nothing leaves.
        let signed_out = corpus(&url, None);
        policy.apply_export_setting(
            ExportSetting::OnByDefault,
            credential_ready(&connection, &signed_out),
        );
        assert!(!policy.export_enabled);
        assert_eq!(
            store
                .submit(&policy, &connection, &signed_out)
                .await
                .unwrap()["status"],
            "export_disabled"
        );
        assert_eq!(seen.lock().unwrap().len(), 1);

        // Another account never exports account A's pending report.
        let account_b = corpus(&url, Some("credential-b"));
        policy.apply_export_setting(ExportSetting::OnByDefault, true);
        assert_eq!(
            store
                .submit(&policy, &connection, &account_b)
                .await
                .unwrap()["status"],
            "no_eligible_pending_reports"
        );
        assert_eq!(seen.lock().unwrap().len(), 1);

        // Back as account A with sharing on: the report kept during the opt-out
        // is delivered; the private-evidence one still is not.
        let resumed = store
            .submit(&policy, &connection, &account_a)
            .await
            .unwrap();
        assert_eq!(resumed["submitted_count"], 1);
        let delivered = seen.lock().unwrap().clone();
        assert_eq!(delivered.len(), 2);
        assert_eq!(delivered[1]["event_id"], kept["event_id"]);
        assert!(delivered
            .iter()
            .all(|v| v.get("knowledge_request").is_none()));
        assert!(!delivered
            .iter()
            .any(|v| v["event_id"] == private["event_id"]));
    }
}
