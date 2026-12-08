use utoipa::OpenApi;

use crate::routes::{self, account, auth, health, projects, sessions};

#[derive(OpenApi)]
#[openapi(
    info(
        title = "RasterVeil API",
        description = "Optional accounts, cloud project storage and preferences for the RasterVeil editor. \
            Authentication uses an HttpOnly session cookie; state-changing requests must send \
            `X-Requested-With: rasterveil` from the app origin.",
    ),
    paths(
        health::health, health::ready,
        auth::me, auth::register, auth::login, auth::login_2fa, auth::logout, auth::verify_email,
        auth::resend_verification, auth::forgot_password, auth::reset_password,
        account::update, account::change_password, account::delete, account::export, account::storage,
        account::totp_setup, account::totp_enable, account::totp_disable, account::regenerate_recovery_codes,
        account::get_preferences, account::put_preferences,
        sessions::list, sessions::revoke, sessions::revoke_others,
        projects::list, projects::create, projects::get, projects::rename, projects::delete,
        projects::versions, projects::upload, projects::download, projects::thumbnail,
    ),
    components(schemas(routes::ErrorBody, routes::ErrorInfo, routes::UserDto, routes::MessageDto)),
    tags(
        (name = "auth", description = "Registration, sign-in and recovery"),
        (name = "account", description = "Profile, security and preferences"),
        (name = "sessions", description = "Signed-in devices"),
        (name = "projects", description = "Cloud projects and versions"),
        (name = "operations", description = "Health checks"),
    )
)]
pub struct ApiDoc;
