The dependency manifests or lockfiles of this repository ({{REPO_NAME}}, at {{REPO_PATH}}) changed since its environment was last prepared. Synchronise the local dependencies, safely.

1. Read `.work/environment.md` if it exists, and the repository's current manifests and lockfiles.
2. Run only the project's own dependency installation command(s) that respect the lockfile (for example `npm ci`, `pnpm install --frozen-lockfile`, `cargo fetch`, `uv sync`, `pip install -r ...` inside the project's virtual environment, `go mod download`, `bundle install`). Do not run any other repository script, do not install anything system-wide and do not use elevated privileges.
3. Never modify, overwrite or delete `.env` files, databases or user files. Do not commit or push.
4. If something fails or needs human input, stop and say exactly what.
5. If the instructions in `.work/environment.md` are now out of date (new runtime version, new tool, new commands), update that file to match what you saw, keeping any notes a human added. Do not put secrets in it.

In your final answer, say what changed in the dependencies, which command you ran and whether it succeeded.
