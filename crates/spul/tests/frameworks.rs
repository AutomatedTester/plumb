//! `spul init` recognising web frameworks, held to what `spec/skills.md`
//! says of them ("Web frameworks").

use std::{fs, path::Path, process::Command};

use spul_protocol::validate::{errors, Schema};
use tempfile::TempDir;

/// A repository named `shop` holding `files`.
fn repo(files: &[(&str, &str)]) -> (TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("shop");
    fs::create_dir_all(root.join(".git")).unwrap();
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    (dir, root)
}

fn init(root: &Path, args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_spul"))
        .arg("init")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    let text = [out.stdout, out.stderr].concat();
    (out.status.code().unwrap(), String::from_utf8(text).unwrap())
}

/// The `spul.toml` that `spul init --config` writes for `files`: its text,
/// and its tables once held to the schemas.
#[track_caller]
fn configured(files: &[(&str, &str)]) -> (String, toml::Table) {
    let (_dir, root) = repo(files);
    let (code, said) = init(&root, &["--config"]);
    assert_eq!(code, 0, "{said}");
    let text = fs::read_to_string(root.join("spul.toml")).unwrap_or_else(|e| panic!("{e}: {said}"));
    let table = tables(&text);
    let (code, again) = init(&root, &["--config", "--check"]);
    assert_eq!(code, 0, "running it again changes nothing: {again}");
    (text, table)
}

#[track_caller]
fn tables(text: &str) -> toml::Table {
    let table: toml::Table = toml::from_str(text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    let mut services = table.clone();
    services.retain(|key, _| ["services", "slices", "databases"].contains(&key));
    let value = serde_json::to_value(&services).unwrap();
    valid(Schema::Services, "ServicesConfig", &value, text);
    if let Some(world) = table.get("world") {
        let value = serde_json::to_value(world).unwrap();
        valid(Schema::World, "World", &value, text);
    }
    table
}

#[track_caller]
fn valid(schema: Schema, name: &str, value: &serde_json::Value, text: &str) {
    let errors = errors(schema, name, value);
    assert!(errors.is_empty(), "{errors:?}\n{text}");
}

#[track_caller]
fn same(table: &toml::Table, expected: &str) {
    let expected: toml::Table = toml::from_str(expected).unwrap();
    assert_eq!(table, &expected, "\n{table}\nis not\n{expected}");
}

const NEXT: &str = r#"{
  "name": "@acme/web",
  "scripts": {
    "start": "next start",
    "worker": "node --env-file-if-exists=.env --import tsx src/worker.ts",
    "db:migrate": "node --env-file-if-exists=.env --import tsx src/db/migrate.ts"
  },
  "dependencies": { "next": "16.5.3", "react": "19.3.1", "pg": "^8.23.1" }
}"#;

#[test]
fn a_next_app_is_a_service_with_its_worker_and_database() {
    let (text, table) = configured(&[
        ("package.json", NEXT),
        ("package-lock.json", "{}"),
        ("src/db/migrate.ts", ""),
        (
            ".env.example",
            "# where mail goes\nMAIL_KEY=re_live_123\nDATABASE_URL=postgres://localhost/shop\n",
        ),
    ]);
    same(
        &table,
        r#"
        [services.web]
        start = ["node", "node_modules/next/dist/bin/next", "start"]
        runtime = "node"
        port = 4001
        database = "web"
        env = { NODE_ENV = "production" }
        workers = [["node", "--import", "tsx", "src/worker.ts"]]

        [databases.web]
        engine = "postgres"

        [databases.web.migrate]
        command = ["node", "--import", "tsx", "src/db/migrate.ts"]
        inputs = ["package-lock.json", "src/db"]

        [slices.web]
        services = ["web"]

        [world]
        slice = "web"
        "#,
    );
    assert!(text.contains("MAIL_KEY"), "{text}");
    assert!(!text.contains("re_live_123"), "never a value: {text}");
}

#[test]
fn a_next_app_that_is_exported_is_a_directory() {
    let (_, table) = configured(&[
        ("package.json", NEXT),
        (
            "next.config.ts",
            "export default {\n  output: 'export',\n};\n",
        ),
    ]);
    same(
        &table,
        r#"
        [world.fixtures.web]
        match = { url = "http://web/*" }
        response = { dir = "out" }
        "#,
    );
}

#[test]
fn next_is_started_from_where_a_workspace_installs_it() {
    let (_, table) = configured(&[
        (
            "package.json",
            r#"{ "name": "root", "workspaces": ["apps/*"] }"#,
        ),
        ("package-lock.json", "{}"),
        ("node_modules/next/dist/bin/next", ""),
        (
            "apps/web/package.json",
            r#"{ "name": "web", "dependencies": { "next": "16" } }"#,
        ),
    ]);
    let web = &table["services"]["web"];
    assert_eq!(web["dir"].as_str(), Some("apps/web"));
    assert_eq!(
        web["start"][1].as_str(),
        Some("../../node_modules/next/dist/bin/next")
    );
}

#[test]
fn a_nuxt_app_is_the_server_it_builds() {
    let (_, table) = configured(&[
        (
            "package.json",
            r#"{ "scripts": { "db:migrate": "drizzle-kit migrate" },
                 "dependencies": { "nuxt": "^4.7.1", "vue": "^3.5", "pg": "^8" },
                 "devDependencies": { "drizzle-kit": "^0.31.11", "vite": "^8" } }"#,
        ),
        ("pnpm-lock.yaml", ""),
        (
            "drizzle.config.ts",
            "export default defineConfig({\n  out: './server/migrations',\n})\n",
        ),
        ("server/migrations/0000_first.sql", ""),
    ]);
    same(
        &table,
        r#"
        [services.shop]
        start = ["node", ".output/server/index.mjs"]
        runtime = "node"
        port = 4001
        database = "shop"
        env = { NODE_ENV = "production" }

        [databases.shop]
        engine = "postgres"

        [databases.shop.migrate]
        command = ["node", "node_modules/drizzle-kit/bin.cjs", "migrate"]
        inputs = ["drizzle.config.ts", "pnpm-lock.yaml", "server/migrations"]

        [slices.shop]
        services = ["shop"]

        [world]
        slice = "shop"
        "#,
    );
}

const REACT: &[(&str, &str)] = &[
    (
        "web/package.json",
        r#"{ "name": "web", "dependencies": { "react": "19" }, "devDependencies": { "vite": "^8" } }"#,
    ),
    ("web/index.html", "<div id=root></div>"),
    (
        "web/vite.config.ts",
        "// proxy: { '/old': 1 }\nexport default defineConfig({\n  server: { proxy: { '/api': api, '/files/': { target: 'http://x', } } },\n})\n",
    ),
];

#[test]
fn a_single_page_app_is_served_beside_its_back_end() {
    let files = [
        REACT,
        &[
            ("api/pyproject.toml", "[project]\nname = \"api\"\ndependencies = [\"fastapi[standard]>=0.1\", \"psycopg[binary]\", \"alembic\", \"procrastinate\"]\n"),
            ("api/uv.lock", ""),
            ("api/alembic.ini", "[alembic]\nscript_location = %(here)s/migrations\n"),
            ("api/migrations/env.py", ""),
            ("api/app/main.py", "app = FastAPI()"),
        ],
    ]
    .concat();
    let (text, table) = configured(&files);
    assert!(text.contains("procrastinate jobs"), "{text}");
    same(
        &table,
        r#"
        [services.api]
        start = [".venv/bin/python", "-m", "fastapi", "run"]
        dir = "api"
        runtime = "python"
        port = 4001
        database = "api"

        [databases.api]
        engine = "postgres"

        [databases.api.migrate]
        command = [".venv/bin/python", "-m", "alembic", "upgrade", "heads"]
        dir = "api"
        inputs = ["api/alembic.ini", "api/migrations", "api/uv.lock"]

        [slices.api]
        services = ["api"]

        [world]
        slice = "api"

        [world.fixtures.web]
        match = { url = "http://api/*" }
        response = { dir = "web/dist", fallback = "index.html", except = ["/api/*", "/files/*"] }
        "#,
    );
}

#[test]
fn a_single_page_app_alone_says_that_its_back_end_is_missing() {
    let (text, table) = configured(REACT);
    same(
        &table,
        r#"
        [world.fixtures.web]
        match = { url = "http://web/*" }
        response = { dir = "web/dist", fallback = "index.html", except = ["/api/*", "/files/*"] }
        "#,
    );
    assert!(
        text.contains("# It sends /api and /files to a back end"),
        "{text}"
    );
}

#[test]
fn an_angular_app_is_the_browser_directory_of_its_build() {
    let (_, table) = configured(&[
        (
            "package.json",
            r#"{ "name": "x", "dependencies": { "@angular/core": "^22" } }"#,
        ),
        (
            "angular.json",
            r#"{ "projects": {
                 "ui": { "projectType": "library", "root": "projects/ui" },
                 "store": { "projectType": "application", "root": "", "architect": {
                   "build": { "builder": "@angular/build:application", "options": {} },
                   "serve": { "options": { "proxyConfig": "proxy.conf.json" } } } } } }"#,
        ),
        (
            "proxy.conf.json",
            r#"{ "/api": { "target": "http://localhost:3000" } }"#,
        ),
    ]);
    same(
        &table,
        r#"
        [world.fixtures.store]
        match = { url = "http://store/*" }
        response = { dir = "dist/store/browser", fallback = "index.html", except = ["/api/*"] }
        "#,
    );
}

#[test]
fn a_django_project_is_served_and_migrated_as_its_manage_py_says() {
    let (text, table) = configured(&[
        ("pyproject.toml", "[project]\nname = \"shop\"\ndependencies = [\"Django>=6.1\", \"psycopg[binary]>=3\", \"django-tasks-db\", \"gunicorn>=27 ; sys_platform != 'win32'\"]\n"),
        ("uv.lock", ""),
        ("manage.py", "os.environ.setdefault(\"DJANGO_SETTINGS_MODULE\", \"config.settings\")\n"),
        ("config/settings.py", ""),
        ("config/wsgi.py", ""),
        ("orders/migrations/0001_initial.py", ""),
        ("catalogue/migrations/0001_initial.py", ""),
    ]);
    same(
        &table,
        r#"
        [services.shop]
        start = [".venv/bin/python", "-m", "gunicorn", "config.wsgi"]
        runtime = "python"
        port = 4001
        database = "shop"
        workers = [[".venv/bin/python", "manage.py", "db_worker"]]

        [databases.shop]
        engine = "postgres"

        [databases.shop.migrate]
        command = [".venv/bin/python", "manage.py", "migrate"]
        inputs = ["catalogue/migrations", "config/settings.py", "orders/migrations", "uv.lock"]

        [slices.shop]
        services = ["shop"]

        [world]
        slice = "shop"
        "#,
    );
    assert!(text.contains("ALLOWED_HOSTS"), "{text}");
}

#[test]
fn a_rails_app_has_its_other_databases_and_its_jobs() {
    let (text, table) = configured(&[
        ("Gemfile", "source \"https://rubygems.org\"\ngem \"rails\", \"~> 8.1\"\ngem \"pg\", \"~> 1.1\"\n"),
        ("Gemfile.lock", ""),
        ("bin/rails", ""),
        ("bin/jobs", ""),
        ("config/routes.rb", "get \"up\" => \"rails/health#show\", as: :rails_health_check\n"),
        ("config/database.yml", "default: &default\n  adapter: postgresql\n\nproduction:\n  primary: &primary_production\n    <<: *default\n  cache:\n    <<: *primary_production\n  queue:\n    <<: *primary_production\n"),
        ("config/environments/production.rb", "  # config.assume_ssl = true\n  config.force_ssl = true\n"),
        ("db/schema.rb", ""),
    ]);
    same(
        &table,
        r#"
        [services.shop]
        start = ["ruby", "bin/rails", "server"]
        runtime = "ruby"
        port = 4001
        ready = "/up"
        database = "shop"
        env = { RAILS_ENV = "production", SECRET_KEY_BASE_DUMMY = "1", SOLID_QUEUE_SUPERVISOR_MODE = "async" }
        workers = [["ruby", "bin/jobs"]]

        [databases.shop]
        engine = "postgres"
        also = { CACHE_DATABASE_URL = "cache", QUEUE_DATABASE_URL = "queue" }

        [databases.shop.migrate]
        command = ["ruby", "bin/rails", "db:prepare"]
        env = { RAILS_ENV = "production", SECRET_KEY_BASE_DUMMY = "1" }
        inputs = ["Gemfile.lock", "config", "db"]

        [slices.shop]
        services = ["shop"]

        [world]
        slice = "shop"
        "#,
    );
    assert!(text.contains("force_ssl"), "{text}");
}

#[test]
fn a_nest_app_and_an_express_app_start_as_their_scripts_do() {
    let (_, table) = configured(&[
        (
            "a/package.json",
            r#"{ "name": "orders", "scripts": { "start:prod": "node dist/main" }, "dependencies": { "@nestjs/core": "11" } }"#,
        ),
        (
            "b/package.json",
            r#"{ "name": "mail", "scripts": { "start": "node src/server.js" }, "dependencies": { "express": "5" } }"#,
        ),
    ]);
    same(
        &table,
        r#"
        [services.orders]
        start = ["node", "dist/main"]
        dir = "a"
        runtime = "node"
        port = 4001
        env = { NODE_ENV = "production" }

        [services.mail]
        start = ["node", "src/server.js"]
        dir = "b"
        runtime = "node"
        port = 4002
        env = { NODE_ENV = "production" }

        [slices.app]
        services = ["orders", "mail"]

        [world]
        slice = "app"
        "#,
    );
}

#[test]
fn an_app_that_nothing_says_how_to_start_is_only_named() {
    let (_dir, root) = repo(&[
        (
            "api/pyproject.toml",
            "[project]\nname = \"api\"\ndependencies = [\"flask\"]\n",
        ),
        (
            "jobs/package.json",
            r#"{ "scripts": { "start": "npm run build && node ." }, "dependencies": { "express": "5" } }"#,
        ),
    ]);
    let (code, said) = init(&root, &["--config"]);
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("found Flask in api"), "{said}");
    assert!(said.contains("found Express in jobs"), "{said}");
    assert!(!root.join("spul.toml").exists());
}

#[test]
fn without_config_the_tables_are_only_printed() {
    let (_dir, root) = repo(&[("package.json", NEXT)]);
    let (code, said) = init(&root, &[]);
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("found Next.js"), "{said}");
    assert!(said.contains("[services.web]"), "{said}");
    assert!(said.contains("spul init --config"), "{said}");
    assert!(!root.join("spul.toml").exists());
    let (code, said) = init(&root, &["--check"]);
    assert_eq!(code, 0, "not a change: {said}");
    let (code, said) = init(&root, &["--check", "--config"]);
    assert_eq!(code, 1, "{said}");
    assert!(said.contains("would write spul.toml"), "{said}");
    assert!(!root.join("spul.toml").exists());
}

#[test]
fn what_spul_toml_holds_stays_and_names_an_app() {
    let mut files = REACT.to_vec();
    let old = "# ours\r\n[world]\r\nseed = 7\r\n\r\n[services.web]\r\nstart = [\"node\", \"x.js\"]\r\ndir = \"./old\"\r\nruntime = \"node\"\r\nport = 4001";
    files.push(("spul.toml", old));
    files.push((
        "old/package.json",
        r#"{ "name": "old", "dependencies": { "next": "15" } }"#,
    ));
    files.push((
        "new/package.json",
        r#"{ "name": "new", "dependencies": { "next": "16" } }"#,
    ));
    let (_dir, root) = repo(&files);
    let (code, said) = init(&root, &["--config"]);
    assert_eq!(code, 0, "{said}");
    assert!(!said.contains("in old"), "{said}");
    let text = fs::read_to_string(root.join("spul.toml")).unwrap();
    assert!(text.starts_with(old), "{text}");
    assert!(
        !text.replace("\r\n", "").contains('\n'),
        "its line ends: {text:?}"
    );
    let table = tables(&text);
    assert_eq!(table["world"]["seed"].as_integer(), Some(7));
    assert_eq!(table["services"]["new"]["port"].as_integer(), Some(4002));
    assert_eq!(table["slices"]["new"]["services"][0].as_str(), Some("new"));
    assert!(table["world"]["fixtures"].get("web").is_some());
}

#[test]
fn a_file_the_tables_do_not_fit_in_is_an_error() {
    for old in ["world = { seed = 7 }\n", "not toml"] {
        let mut files = REACT.to_vec();
        files.push(("spul.toml", old));
        let (_dir, root) = repo(&files);
        let (code, said) = init(&root, &["--config"]);
        assert_eq!(code, 2, "{said}");
        assert!(said.contains("spul.toml"), "{said}");
        assert_eq!(fs::read_to_string(root.join("spul.toml")).unwrap(), old);
        assert!(!root.join("AGENTS.md").exists(), "nothing is written");
        let (code, said) = init(&root, &[]);
        assert_eq!(code, 0, "not asked to change it: {said}");
    }
}

#[test]
fn libraries_tests_and_what_is_installed_are_no_apps() {
    let (_dir, root) = repo(&[
        (
            "ui/package.json",
            r#"{ "name": "ui", "peerDependencies": { "react": "19" }, "devDependencies": { "vite": "8", "react": "19", "next": "16" } }"#,
        ),
        ("node_modules/x/package.json", NEXT),
        ("tests/samples/x/package.json", NEXT),
        (
            "plugin/pyproject.toml",
            "[project]\nname = \"plugin\"\ndependencies = [\"django\"]\n",
        ),
        ("engine/Gemfile", "gem \"rails\"\n"),
    ]);
    let (code, said) = init(&root, &[]);
    assert_eq!(code, 0, "{said}");
    assert!(!said.contains("found"), "{said}");
}
