<p align="center"><img src="docs/logo.png" width="88" height="88" alt=""></p>

<h1 align="center">Still</h1>

<p align="center">A calm, keyboard-first code editor for Python, Java and more.<br>
Quiet on the surface, a full IDE underneath. Built with Tauri, Rust and React.</p>

<p align="center">
  <a href="https://github.com/Yuyao24/still-ide/releases"><b>Download</b></a> ·
  <a href="INSTALL.md">Install guide</a> ·
  <a href="#keyboard">Shortcuts</a> ·
  <a href="#building-from-source">Build from source</a>
</p>

![Still with the file tree, the editor, the run output and the assistant](docs/screenshots/editor.png)

Still keeps the screen plain: hairline panels, square corners, one ink colour, short quiet motion.
Underneath that it is a complete IDE, with language servers, a debugger, tests with coverage, Git,
terminals, SSH remotes, notebooks, a database browser, and an assistant that asks before it changes
anything.

## Download

Get the latest build from [**Releases**](https://github.com/Yuyao24/still-ide/releases):

| System | File |
| --- | --- |
| Windows 10 and 11 | `Still_x.y.z_x64-setup.exe` (installs for your user, no administrator rights) |
| macOS | `Still_x.y.z_*.dmg` |
| Linux | `.deb` or `.AppImage` |

Still updates itself. When a newer build is out it offers **Restart to update**. The installers aren't
code-signed yet, so Windows SmartScreen may warn you the first time: choose **More info → Run anyway**.
[INSTALL.md](INSTALL.md) has the details, plus building from source and uninstalling.

## A short tour

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/home.png" alt="Home: a greeting, Continue, and your projects"></td>
    <td width="50%"><img src="docs/screenshots/overview.png" alt="Overview: the open files and tools as windows"></td>
  </tr>
  <tr>
    <td><b>Home.</b> Continue where you left off, open or clone a project, connect to a server.</td>
    <td><b>Overview</b> (Ctrl+Alt+O). Every open file and tool as a window, plus your workspaces and layouts.</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/focus-dark.png" alt="Focus mode in the dark theme"></td>
    <td width="50%" valign="top"><b>Focus</b> (Ctrl+.). Only the code: the current line stays centred and bright, the rest dims, and
      a thin timeline marks where you edited. Run without leaving it; Esc brings everything back.<br><br>
      19 themes in light and dark, with code colours you can choose separately. Your own background picture
      and a soft, frosted window transparency are under Settings.</td>
  </tr>
</table>

## What it does

**Writing code**
- CodeMirror 6 with highlighting for about 25 languages, multiple cursors, split editors, a minimap, sticky
  headers, a line guide, folding, and find and replace across files.
- Language servers when installed: Pyright for Python, Eclipse JDT for Java, TypeScript, rust-analyzer,
  gopls and clangd. You get completion, hover, go to definition, rename, quick fixes and inlay hints.
- Smart typing that knows the language, such as `class` → `__init__`, docstrings, and `sout` in Java.
  Snippets, file templates, format on save, and spell check in comments and prose.
- Refactorings: extract variable, function or method, and inline. Moving or renaming a file updates the
  imports that point at it.
- Optional inline AI suggestions (grey text, Tab to accept) from Claude, GitHub Models, OpenAI, Gemini,
  DeepSeek, Kimi or a local Ollama model.

**Running and debugging**
- Ctrl+Enter runs the file: Python (using the project's `.venv`), Java, JavaScript, Go, Ruby, shell and more.
  Programs can read input, and you can set arguments and environment per file.
- A debugger for Python and Java, on this computer or over SSH, with conditional breakpoints and logpoints.
- Tests with pytest, unittest or JUnit (Maven or Gradle), with coverage in the gutter and the file tree.
- A sampling profiler with a flame graph, and a memory view.
- Jupyter notebooks, dev containers, and previews for Markdown, LaTeX, PDF, SVG and images.

**Project tools**
- Git: stage, commit, push and pull, branches, a commit graph, blame, file history and a three-way merge.
  Sign in to GitHub from Settings, and optionally sign commits so they show as **Verified**.
- A real terminal (xterm.js on a native PTY) with as many sessions as you like, in your own shell.
- Packages: search PyPI, manage virtual environments, resolve Maven and Gradle dependencies.
- A database browser for SQLite and Postgres. Edit rows, run SQL, export to CSV.
- SSH remotes: open a folder on a server as a project, then edit, run, debug and open terminals there,
  with port forwards. Uses your system's OpenSSH, so your keys and config just work.
- Local history for every save, independent of Git.

**The assistant** (Ctrl+Shift+A)
- **Ask** answers questions about your project and never changes anything.
- **Agent** makes changes: it reads the code first, then shows every edit as a diff and every command for
  your OK.
- It works with Claude, GitHub Models, OpenAI, Gemini, DeepSeek, Kimi, or Ollama offline. Keys are kept in
  the system keychain.

**Calm by design**
- Overview, focus mode, saved layouts, and an idle screen that shows an excerpt of your code and today's
  numbers.
- An optional journal of saves, runs and commits.
- Keymaps for Still, VS Code or JetBrains habits. Reduced motion is respected everywhere.
- Which panels are open carries over to the next project you open.

## Keyboard

Ctrl on Windows and Linux, Cmd on macOS.

| Shortcut | Action |
| --- | --- |
| Ctrl + P (or K) | Go to a file |
| Ctrl + Shift + K | Run a command |
| Ctrl + Enter | Run the current file |
| Ctrl + Shift + Enter | Check or compile only |
| Ctrl + . | Focus mode (Esc leaves) |
| Ctrl + Alt + O | Overview (Esc returns) |
| Ctrl + Shift + A | Assistant |
| Ctrl + B / Ctrl + J | Sidebar / terminal and output |
| Ctrl + Shift + E / F / G | Files / search in files / Git |
| Ctrl + Shift + Y | Minimap |
| Ctrl + \ | Split the editor |
| Ctrl + Shift + M | Fill the window with the current panel |
| Ctrl + Shift + R | Refactor (in the editor) |
| Ctrl + Alt + G | Go to line |
| Ctrl + Shift + ` | New terminal |
| Ctrl + Shift + O | Open a single file |
| Ctrl + O | Open a folder |
| Ctrl + Shift + H | Home |
| Ctrl + , | Settings |

## Building from source

You need [Node.js](https://nodejs.org) 20 or newer, [Rust](https://rustup.rs) (stable), and the
[Tauri prerequisites](https://tauri.app/start/prerequisites/) for your system.

```bash
npm ci
```

```bash
npm run tauri dev
```

`npm run tauri build` makes installers for your system in `src-tauri/target/release/bundle`.
`npm run dev` serves a browser preview with a sample project, which is handy for UI work. Running code,
terminals, Git remotes and SSH need the desktop app.

| Folder | What's there |
| --- | --- |
| `src/` | The React app: `App.tsx` (shell), `Home.tsx`, `Ide.tsx` (workbench), the editor, panels, viewers, settings and themes |
| `src-tauri/src/` | The Rust side: files and projects, runners, terminals, Git, language servers, debuggers, SSH, packages, databases, AI keys and the uninstaller |
| `scripts/`, `uninstall/` | Install and uninstall scripts |
| `.github/workflows/` | Builds installers for Windows, macOS and Linux on every push and publishes them to Releases |

## Where Still keeps things

Settings, themes, saved servers and the project list live in one `config.json` in the app's config folder
(shown in **Settings → About**). API keys and database passwords go to the system keychain. Still writes
nothing into your projects except what you ask for, such as `bin/` from compiling Java or a `.venv` you create.
