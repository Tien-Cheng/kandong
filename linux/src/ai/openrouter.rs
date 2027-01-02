//! Signing in to OpenRouter through the browser (PKCE), for a key of its own.

use super::{Cancel, Error};
use crate::settings::BackendConfig;

/// Blocks until the user is done or `cancel` is set, then keeps the key in the keyring under
/// `config.openrouter_account()`.
pub fn sign_in(_config: &BackendConfig, _cancel: &Cancel, _open_browser: &dyn Fn(&str)) -> Result<(), Error> {
    Err(Error::Failed("Not built yet.".into()))
}

pub fn sign_out(config: &BackendConfig) {
    crate::secrets::delete(&config.openrouter_account());
}
