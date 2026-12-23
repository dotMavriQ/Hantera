use laravel::Application;
use laravel::foundation::ApplicationBuilder;

/// Create a fresh application for tests, reading `.env.testing` or `.env` with the overrides below.
pub fn create() -> Application {
    configure().create()
}

pub fn configure() -> ApplicationBuilder {
    crate::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("APP_ENV", "testing"),
            ("APP_DEBUG", "true"),
            ("BCRYPT_ROUNDS", "4"),

            ("CACHE_STORE", "memory"),
            ("FEATURE_STORE", "memory"),

            ("MAIL_MAILER", "log"),
            // Never the imported production copy in storage/app/hantera.sqlite.
            ("DATABASE_URL", "sqlite:storage/app/testing.sqlite?mode=rwc&busy_timeout=5000"),
            ("HANTERA_PUSH_CAPTURE", "true"),
            ("OTEL_SDK_DISABLED", "true"),
            ("QUEUE_CONNECTION", "sync"),

            ("SESSION_DRIVER", "memory"),

            ("WORKFLOW_STORE", "memory"),
        ])
        .refresh_database()
}
