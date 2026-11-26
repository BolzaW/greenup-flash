/// Code d'authentification simplifié accepté par le firmware custom V00.11.90+.
pub const CUSTOM_FIRMWARE_AUTH_CODE: &str = "12345";

/// Identifiants matériels et logiciels interrogés sur la borne pour le calcul de `UpdateAuth:`.
#[derive(Debug, Clone)]
pub struct BoardAuthIdentity {
    pub conf: String,
    pub fw_version: String,
    pub hw_version: String,
    pub module_id_a: String,
    pub module_id_b: String,
}

/// Calcule le code `UpdateAuth:` attendu par la borne pour basculer dans le bootloader STK500v2.
pub fn compute_update_auth(identity: &BoardAuthIdentity) -> anyhow::Result<String> {
    if identity.fw_version == "001190" {
        return Ok(CUSTOM_FIRMWARE_AUTH_CODE.to_string());
    }

    anyhow::bail!(
        "Calcul UpdateAuth constructeur non encore implémenté (FW détecté : {})",
        identity.fw_version
    )
}
