//! Settings › Package registries: the company's Docker registry, pip index
//! and npm registry (`package_registries:` in settings.yaml). Each names a
//! Lock box entry, never a secret; the egress proxy adds it
//! ([`super::registry_proxy`]). Saved only when each named entry can serve
//! its registry, so a wrong entry shows here, not at the first install.

use reqwest::Url;

use crate::services::domain::settings::PackageRegistries;
use crate::services::AppState;

/// The registries set now
pub fn settings(state: &AppState) -> PackageRegistries {
    state
        .store()
        .read(|repo| repo.settings().package_registries().clone())
}

/// Saves the registries (settings.yaml, validated by the domain), after
/// checking each named Lock box entry against its registry's URL
pub async fn save_settings(state: &AppState, registries: PackageRegistries) -> Result<(), String> {
    use crate::services::domain::EntityKind;
    use crate::services::repos::SingletonRepository;

    let registries = registries.validated().map_err(|e| e.to_string())?;
    for (label, upstream) in [("pip", &registries.pip), ("npm", &registries.npm)] {
        let Some(upstream) = upstream else {
            continue;
        };
        let url = Url::parse(&upstream.url).map_err(|e| format!("The {label} URL: {e}"))?;
        crate::services::lock_box::check_registry_entry(state, &upstream.entry, &url)
            .await
            .map_err(|e| format!("The {label} registry: {e}"))?;
    }
    let mut settings = state.store().read(|repo| repo.settings().clone());
    settings
        .set_package_registries(registries)
        .map_err(|e| e.to_string())?;
    let store = state.store().clone();
    tokio::task::spawn_blocking(move || {
        store.repos().settings.save(&settings)?;
        store.commit(EntityKind::Settings, "settings")?;
        Ok::<_, String>(())
    })
    .await
    .map_err(|e| format!("Settings write failed: {e}"))?
}
