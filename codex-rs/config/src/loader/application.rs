//! Reads application requirements independently of user, project, and cloud configuration.
//! Captured local layers retain their positions around cloud layers during composition.

use crate::ApplicationRequirementsToml;
use crate::CloudRequirementsTomlBundle;
use crate::RequirementsLayerEntry;
use crate::compose_requirements;
use std::io;
use toml::Value;

/// Local application sources captured without waiting for a cloud request.
#[derive(Clone, Debug, Default)]
pub struct LocalApplicationRequirements {
    system: Option<RequirementsLayerEntry>,
    mdm: Option<RequirementsLayerEntry>,
    ignore_managed: bool,
}

impl LocalApplicationRequirements {
    /// Composes system, cloud, and MDM application policy in the normal requirements order.
    pub fn compose(
        &self,
        cloud: CloudRequirementsTomlBundle,
    ) -> io::Result<Option<ApplicationRequirementsToml>> {
        if self.ignore_managed {
            return Ok(None);
        }
        let mut layers = self.system.clone().into_iter().collect::<Vec<_>>();
        for layer in cloud.into_layers() {
            layers.extend(application_layer(layer)?);
        }
        layers.extend(self.mdm.clone());
        Ok(compose_requirements(layers)?
            .and_then(|requirements| requirements.into_toml().application))
    }
}

fn application_layer(layer: RequirementsLayerEntry) -> io::Result<Option<RequirementsLayerEntry>> {
    let (source, mut value, _base_dir) = layer.into_raw_parts()?;
    let Some(application) = value
        .as_table_mut()
        .and_then(|table| table.remove("application"))
    else {
        return Ok(None);
    };
    Ok(Some(RequirementsLayerEntry::from_toml_value(
        source,
        Value::Table(toml::map::Map::from_iter([(
            "application".into(),
            application,
        )])),
    )))
}
