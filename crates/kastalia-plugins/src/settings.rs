/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Person-edited settings and the read-only Harmos projection.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use harmos_protocol::{host::plugins, model};
use harmos_runtime::plugin::manager::{Management, Manager};
use kastalia_domain::plugin::SettingKey;
use kastalia_protocol::plugin::v1;
use kastalia_runtime::{Workspace, workspace::PluginSettings};

// Local Imports
use crate::runtime::{Error, Result};
use crate::{Manifest, Setting, Value};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Debug, PartialEq, Eq)]
pub struct Preference<'a> {
    pub field: &'a Setting,
    pub value: Value,
    pub overridden: bool,
    pub diagnostic: Option<&'static str>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Manifest {
    /// Read one consistent snapshot in declaration order. Never write back a fallback.
    pub fn list_settings(&self, workspace: &Workspace) -> Result<Vec<Preference<'_>>> {
        let keys = self.keys()?;
        let id = workspace.store().graph_id();
        workspace.read(|graph| Ok(self.fields().iter().zip(keys).map(|(field, key)| field.resolve(key.read(graph, id))).collect()))
    }

    pub fn set_setting(&self, workspace: &mut Workspace, id: &str, value: Value) -> Result<()> {
        self.write_setting(workspace, id, Some(value))
    }

    pub fn reset_setting(&self, workspace: &mut Workspace, id: &str) -> Result<()> {
        self.write_setting(workspace, id, None)
    }

    fn write_setting(&self, workspace: &mut Workspace, id: &str, value: Option<Value>) -> Result<()> {
        self.validate()?;
        let field = self.fields().iter().find(|f| f.id == id).ok_or(Error::Invalid("unknown setting"))?;
        if value.as_ref().is_some_and(|v| !field.accepts(v)) {
            return Err(Error::Invalid("invalid setting value"));
        }
        workspace.set_plugin_setting(&self.key(field)?, value.map(Value::encode))?;
        Ok(())
    }

    fn fields(&self) -> &[Setting] {
        self.contributes.settings.as_ref().map_or(&[], |settings| &settings.fields)
    }

    fn key(&self, field: &Setting) -> Result<SettingKey> {
        let schema = self.contributes.settings.as_ref().expect("declared setting").schema;
        SettingKey::new(&self.id, schema, &field.id).map_err(Error::host)
    }

    fn keys(&self) -> Result<Vec<SettingKey>> {
        self.validate()?;
        self.fields().iter().map(|field| self.key(field)).collect()
    }
}

impl Setting {
    fn resolve<E>(&self, stored: std::result::Result<Option<&str>, E>) -> Preference<'_> {
        let overridden = !matches!(stored, Ok(None));
        let valid = stored.ok().flatten().and_then(Value::decode).filter(|v| self.accepts(v));
        Preference {
            field: self,
            diagnostic: (overridden && valid.is_none()).then_some("Invalid synced setting. Using the manifest default."),
            value: valid.unwrap_or_else(|| self.default.clone()),
            overridden,
        }
    }
}

impl Value {
    fn encode(self) -> String {
        match self {
            Self::Text(s) => format!("t:{s}"),
            Self::Integer(n) => format!("i:{n}"),
            Self::Flag(b) => format!("b:{b}"),
        }
    }

    fn decode(s: &str) -> Option<Self> {
        match s.split_once(':')? {
            ("t", text) => Some(Self::Text(text.into())),
            ("i", n) => n.parse().ok().map(Self::Integer),
            ("b", b) => b.parse().ok().map(Self::Flag),
            _ => None,
        }
    }

    pub(crate) fn harmos(&self) -> model::SettingValue {
        use model::setting_value::Value as Scalar;
        let value = match self {
            Self::Text(s) => Scalar::Text(s.clone()),
            Self::Flag(b) => Scalar::Flag(*b),
            Self::Integer(n) => Scalar::Integer(*n),
        };
        model::SettingValue { value: Some(value) }
    }
}

/* === Public Functions === */

/// Project on activation and at command admission, including after sync and undo.
/// Harmos maintains its own revision and receipts. Avoid mutations for unchanged snapshots.
pub(crate) async fn project(entries: &Manager, manifest: &Manifest, graph: &PluginSettings) -> Result<v1::GetSettingsResponse> {
    project_values(entries, manifest, desired(manifest, graph).await?).await
}

pub(crate) fn capture(manifest: &Manifest, workspace: &Workspace) -> Result<model::SettingValues> {
    let mut values = model::SettingValues::default();
    for pref in manifest.list_settings(workspace)? {
        if let Some(reason) = pref.diagnostic {
            tracing::warn!(package = %manifest.id, field = %pref.field.id, "{reason}");
        }
        values.values.insert(pref.field.id.clone(), pref.value.harmos());
    }
    Ok(values)
}

pub(crate) async fn project_values(
    entries: &Manager, manifest: &Manifest, desired: model::SettingValues,
) -> Result<v1::GetSettingsResponse> {
    let Some(settings) = &manifest.contributes.settings else { return Ok(Default::default()) };
    let current = entries
        .settings_list(plugins::SettingsListRequest {
            name: Some(manifest.guest.clone()),
            at: None,
        })
        .await
        .map_err(Error::host)?;
    let effective = if current.value.as_ref() == Some(&desired) {
        desired
    } else {
        entries
            .settings_set(plugins::SettingsSetRequest {
                name: manifest.guest.clone(),
                request_id: format!("graph-{:?}", current.revision),
                expected_revision: current.revision,
                value: Some(desired),
            })
            .await
            .map_err(|error| match error.0.code.as_str() {
                "receipt_capacity" | "registry_capacity" => Error::ProjectionFull,
                _ => Error::host(error),
            })?
            .value
            .ok_or(Error::Invalid("missing manager settings"))?
    };
    response(settings, &effective)
}

/* === Private Functions === */

async fn desired(manifest: &Manifest, graph: &PluginSettings) -> Result<model::SettingValues> {
    let stored = graph.values(&manifest.keys()?).await?;
    let mut desired = model::SettingValues::default();
    for (field, raw) in manifest.fields().iter().zip(&stored) {
        let pref = field.resolve(raw.as_ref().map(|s| s.as_deref()));
        if let Some(reason) = pref.diagnostic {
            tracing::warn!(package = %manifest.id, field = %field.id, "{reason}");
        }
        desired.values.insert(field.id.clone(), pref.value.harmos());
    }

    Ok(desired)
}

fn response(settings: &crate::Settings, effective: &model::SettingValues) -> Result<v1::GetSettingsResponse> {
    use model::setting_value::Value as Scalar;
    use v1::typed_setting::Value as Wire;
    let mut values = Vec::with_capacity(settings.fields.len());
    for field in &settings.fields {
        let value = match effective.values.get(&field.id).and_then(|s| s.value.as_ref()) {
            Some(Scalar::Text(s)) => Wire::Text(s.clone()),
            Some(Scalar::Integer(n)) => Wire::Integer(*n),
            Some(Scalar::Flag(b)) => Wire::Flag(*b),
            _ => return Err(Error::Invalid("missing or unsupported manager setting")),
        };
        values.push(v1::TypedSetting { id: field.id.clone(), value: Some(value) });
    }
    Ok(v1::GetSettingsResponse { schema: settings.schema, values })
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use v1::typed_setting::Value as Wire;

    #[test]
    fn live_projection() {
        let mut ws = Workspace::open_in_memory().unwrap();
        let graph = ws.plugin_settings();
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let manifest = crate::runtime_tests::preferences();
        let mut sibling = manifest.clone();
        sibling.id.push_str(".other");
        let read = |m: &Manifest| {
            let values = rt.block_on(desired(m, &graph)).unwrap();
            response(m.contributes.settings.as_ref().unwrap(), &values).unwrap()
        };
        let defaults = read(&manifest);
        manifest.set_setting(&mut ws, "deck", Value::Text("A:B".into())).unwrap();
        manifest.set_setting(&mut ws, "sync", Value::Flag(true)).unwrap();
        manifest.set_setting(&mut ws, "limit", Value::Integer(i64::MAX)).unwrap();
        let current = read(&manifest);
        assert_eq!(current.schema, 1);
        assert_eq!(current.values[0].value, Some(Wire::Text("A:B".into())));
        assert_eq!(current.values[1].value, Some(Wire::Flag(true)));
        assert_eq!(current.values[2].value, Some(Wire::Integer(i64::MAX)));
        assert_eq!(read(&sibling), defaults);
        assert!(ws.undo().unwrap());
        assert_eq!(read(&manifest).values[2], defaults.values[2]);
        let mut peer = Workspace::open_in_memory().unwrap();
        peer.store_mut().adopt_graph_id(graph.graph_id()).unwrap();
        peer.apply_remote(None, &ws.store().unsent(1, 20).unwrap()).unwrap();
        peer.set_plugin_setting(&SettingKey::new(&manifest.id, 1, "deck").unwrap(), Some("b:false".into())).unwrap();
        ws.apply_remote(None, &peer.store().unsent(1, 20).unwrap()).unwrap();
        assert_eq!(read(&manifest).values[0], defaults.values[0]);
    }
}
