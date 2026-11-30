use anyhow::{Context, Result};
use inquire::Confirm;

use super::plan::{Auth, Database, InstallPlan, Proxy, Secret, SecretStore, ServiceUser, Storage};

pub fn confirm_plan(plan: &InstallPlan) -> Result<bool> {
    println!("\nSummary");
    println!("  Engine:          {}", plan.runtime.engine.program());
    println!("  Directory:       {}", plan.dir.display());
    println!(
        "  Secrets:         {}",
        match plan.secrets {
            SecretStore::Files => "secret files in secrets/",
            SecretStore::EnvFile => ".env",
        }
    );
    print_storage(&plan.storage);
    print_database(&plan.database);
    println!("  JWT secret:      {}", origin(&plan.jwt_secret));
    println!("  Secrets key:     {}", origin(&plan.secrets_key));
    print_access(plan);
    println!();
    Confirm::new("Install Home Space with these settings?")
        .with_default(true)
        .prompt()
        .context("reading the answer")
}

fn origin(secret: &Secret) -> &'static str {
    if secret.generated {
        "generated"
    } else {
        "entered"
    }
}

fn print_storage(storage: &Storage) {
    match storage {
        Storage::Volumes => println!("  Storage:         container volumes"),
        Storage::HostDirs { db, files, user } => {
            println!("  Database dir:    {}", db.display());
            println!("  Files dir:       {}", files.display());
            let new = if matches!(user, ServiceUser::Create { .. }) {
                " (new)"
            } else {
                ""
            };
            println!("  Runs as:         {}{new}", user.name());
        }
    }
}

fn print_database(database: &Database) {
    match database {
        Database::Postgres { user, password } => {
            println!("  Database:        PostgreSQL, user {user}");
            println!("  DB password:     {}", origin(password));
        }
        Database::Sqlite => println!("  Database:        SQLite"),
    }
}

fn print_access(plan: &InstallPlan) {
    println!("  Public URL:      {}", plan.public_url);
    println!("  Published on:    {}:{}", plan.listen, plan.port);
    println!(
        "  Reverse proxy:   {}",
        match &plan.proxy {
            Proxy::None => "none".to_owned(),
            Proxy::Nginx { server_name } => format!("nginx ({server_name})"),
            Proxy::Other => "yes".to_owned(),
        }
    );
    println!(
        "  Sign-in:         {}",
        match &plan.auth {
            Auth::Passwords => "passwords".to_owned(),
            Auth::Oidc(oidc) => format!("single sign-on ({})", oidc.issuer),
            Auth::OidcAndPasswords(oidc) =>
                format!("single sign-on ({}) and passwords", oidc.issuer),
        }
    );
}
