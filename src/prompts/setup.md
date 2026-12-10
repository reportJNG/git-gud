Prepare this repository ({{REPO_NAME}}, at {{REPO_PATH}}) so that its local development environment is reproducible, and document it.

Work from what you actually find in the repository. Do not assume any particular language or tooling, and do not invent anything you cannot see.

1. Read the README, other documentation, agent instruction files (AGENTS.md, CLAUDE.md, CONTRIBUTING.md), manifests and lockfiles (package.json, Cargo.toml, pyproject.toml, requirements*.txt, go.mod, Gemfile, composer.json, pom.xml, build.gradle*, *.csproj, Dockerfile, docker-compose*.yml, .tool-versions, .nvmrc, rust-toolchain*, CI workflow files, and similar).
2. Determine: programming languages, frameworks, required runtime versions, package manager(s), dependencies, required system tools, database and other external services, required environment configuration (names of variables only), and the build, test and run commands.
3. Install the project's dependencies only when it is safe: use the lockfile-respecting command of the project's own package manager, inside the repository (a local virtual environment, `node_modules`, `target`, and so on). Do not install anything system-wide, do not use elevated privileges, and do not run arbitrary scripts from the repository other than the package manager's normal install step.
4. Run the relevant checks (build, tests, linters) that need no external services or credentials. Record exactly what you ran and what happened. If something cannot be run, say why.
5. Identify missing prerequisites and configuration that needs input from the human (credentials, service addresses, licences). Never invent values. Never create or modify `.env` files that already exist; if a template such as `.env.example` exists, only describe how to use it.
6. Write `.work/environment.md` in the repository. Create the folder if needed. If the file already exists, update it and keep any notes a human added. Use these sections: Required runtime, Required tools, Package manager, Dependency installation commands, Local development commands, Build and test commands, Required external services, Missing configuration, Known setup limitations. Every statement must come from what you inspected or ran. Do not put secrets or environment variable values in it.
7. Do not commit, push or change any file other than the dependency folders the install creates and `.work/environment.md`.

In your final answer, list what you detected, what you installed, which checks you ran and their results, and what still needs the human.
