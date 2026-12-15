# Changelog

## [0.11.1](https://github.com/Santiago1916/nictalope/compare/v0.11.0...v0.11.1) (2026-12-15)


### Corregido

* **updates:** offer a release only once its binaries are up ([#165](https://github.com/Santiago1916/nictalope/issues/165)) ([a5fe989](https://github.com/Santiago1916/nictalope/commit/a5fe989eb93df7a6d6fbe83396eb9f04ef46bde5))


### Documentación

* **readme:** show what nictalope does again, with the new features ([#169](https://github.com/Santiago1916/nictalope/issues/169)) ([4cda4bc](https://github.com/Santiago1916/nictalope/commit/4cda4bcd46c90736373226c19a90b3777eabbbdd))

## [0.11.0](https://github.com/Santiago1916/nictalope/compare/v0.10.0...v0.11.0) (2026-12-10)


### Añadido

* **api:** task new/list, wait and an MCP server for coordinating agents ([#150](https://github.com/Santiago1916/nictalope/issues/150)) ([6758709](https://github.com/Santiago1916/nictalope/commit/6758709f9d3b09a6c16bb0385c8129e917dd12c7))
* **browser:** pick a page element and send it to the agent ([#156](https://github.com/Santiago1916/nictalope/issues/156)) ([d463f56](https://github.com/Santiago1916/nictalope/commit/d463f569d62aaa9dce89c369747abe8a35efce1f))
* **review:** commit, push and open the PR from the review ([#147](https://github.com/Santiago1916/nictalope/issues/147)) ([112c633](https://github.com/Santiago1916/nictalope/commit/112c63362ab53d45f29316a736a21551287caf98))
* **review:** send PR threads, comments and failing checks to agent ([#149](https://github.com/Santiago1916/nictalope/issues/149)) ([16f6bd3](https://github.com/Santiago1916/nictalope/commit/16f6bd30095d4cfbbc4f59b28815016786a541c8))
* **sessions:** detect 23 more agents and offer them for tasks ([#151](https://github.com/Santiago1916/nictalope/issues/151)) ([762409c](https://github.com/Santiago1916/nictalope/commit/762409ca51b0bd8b5b7043a07c2a3348210e99ec))
* **tasks:** tasks as a worktree with its agent, from a name or issue ([#148](https://github.com/Santiago1916/nictalope/issues/148)) ([7516176](https://github.com/Santiago1916/nictalope/commit/7516176d8b85bdc1e7caec19199ef940381963dc))


### Corregido

* **browser:** sharp viewer with real keys, clicks and page dialogs ([#146](https://github.com/Santiago1916/nictalope/issues/146)) ([a71cd73](https://github.com/Santiago1916/nictalope/commit/a71cd7335ff9546b28bec540166a620aedb6b0a4))
* **tasks:** harden tasks and agent-made tasks after review ([#155](https://github.com/Santiago1916/nictalope/issues/155)) ([25d6976](https://github.com/Santiago1916/nictalope/commit/25d69769c1847099e55c92f97d805180377a15c1))

## [0.10.0](https://github.com/Santiago1916/nictalope/compare/v0.9.0...v0.10.0) (2026-12-08)


### Añadido

* clash guard, weekly summary, asciicast v3 markers and Remote Control ([#136](https://github.com/Santiago1916/nictalope/issues/136)) ([d57f07e](https://github.com/Santiago1916/nictalope/commit/d57f07ee723575ae2aff45f5d14fa7a2fb7058a2))

## [0.9.0](https://github.com/Santiago1916/nictalope/compare/v0.8.0...v0.9.0) (2026-12-07)


### Añadido

* **attempts:** offer to remove merged attempts and sweep old ones ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))
* **checkpoints:** prune refs of repos you stop using ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))
* **flight:** cap flight logs by age and total size ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))
* **keys:** add system_metrics action and docked-panel smoke scenarios ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))
* **metrics:** add toggleable right-side system, RAM, disk, and session metrics panel ([#112](https://github.com/Santiago1916/nictalope/issues/112)) ([32f9f65](https://github.com/Santiago1916/nictalope/commit/32f9f653d3b17c16a39747592c738b9fedb780c8))
* **notify:** native macOS notifications, notification pet and colors, .md preview ([#135](https://github.com/Santiago1916/nictalope/issues/135)) ([aad68c8](https://github.com/Santiago1916/nictalope/commit/aad68c89fa09a0366babbc111711c98f522e671d))
* **pet:** add a hover card, a right-click menu and alerts for failed commands, red CI and full context ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))
* **pet:** redraw the 17 pets at 24x24 with walk cycles, eye tracking and petting ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))
* **welcome:** add a demo agent and livelier pets ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))


### Corregido

* **browser:** kill its Chromium and delete the profile on close and quit ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))
* **daemon:** don't lose a new pane's first output ([#141](https://github.com/Santiago1916/nictalope/issues/141)) ([6bc31af](https://github.com/Santiago1916/nictalope/commit/6bc31afa3a05b2fa47df1cc9d472bbae846f0295))
* **metrics:** dock panel on right with bounded width and dock toggle ([#114](https://github.com/Santiago1916/nictalope/issues/114)) ([0847fbb](https://github.com/Santiago1916/nictalope/commit/0847fbbb7b193812539bc002a676b77c4996b422))
* **metrics:** open metrics in dedicated 400px left panel ([#113](https://github.com/Santiago1916/nictalope/issues/113)) ([4333ced](https://github.com/Santiago1916/nictalope/commit/4333cedcba6ea0a5ffc66bcee691126f6a6390b2))
* reap detached processes, log panics and flag unknown config ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))
* **sysmetrics:** confirm cleanup, add leftovers, scan projects once ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))
* **ui:** readable status colors and narrow-window layout ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))


### Rendimiento

* **app:** drain channels and update status in logic ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))
* **app:** run blocking git and CLI calls off the UI thread ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))
* **attempts:** find and sweep old attempts off the UI thread ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))
* **git:** batch PR lookups per repo and stop port cache churn ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))
* **metrics:** bound the usage index and scan only active sessions ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))
* **pane:** coalesce PTY wakeups and cache sidebar cards ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))


### Documentación

* **architecture:** list the missing modules, views and threads ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))
* **perf:** add 20-pane UI thread measurements ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))
* **perf:** measure the combined build in front, per frame ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))
* slim the README to the promise, a demo GIF and a one-line install ([3545a71](https://github.com/Santiago1916/nictalope/commit/3545a7169c89b82233dcc01464e264f39c04a78b))

## [0.8.0](https://github.com/Santiago1916/nictalope/compare/v0.7.0...v0.8.0) (2026-12-02)


### Añadido

* **voice:** add microphone dictation and spoken agent replies for desktop and mobile ([#104](https://github.com/Santiago1916/nictalope/issues/104)) ([ea6d989](https://github.com/Santiago1916/nictalope/commit/ea6d9893fed2f25f94a6d375c7549075d8ab4853))
* **voice:** promote voice mode and Nocturnal Iris to main ([1386bd7](https://github.com/Santiago1916/nictalope/commit/1386bd77c3000281bf2ba5edd5e1429ce46e28df))

## [0.7.0](https://github.com/Santiago1916/nictalope/compare/v0.6.0...v0.7.0) (2026-12-02)


### Añadido

* **remote:** add local-first mobile web terminal over LAN and Tailscale ([#100](https://github.com/Santiago1916/nictalope/issues/100)) ([0e837be](https://github.com/Santiago1916/nictalope/commit/0e837bed160141d46002c5479fdfe6dc50dc38d8))
* **remote:** promote remote web terminal to main ([0122445](https://github.com/Santiago1916/nictalope/commit/0122445e0d6afb472670b2b03a1796d03c5460d3))


### Corregido

* **sessions:** preserve per-pane CLAUDE_CONFIG_DIR across restarts ([09ff729](https://github.com/Santiago1916/nictalope/commit/09ff729d4c2bcac5ee0dca811b338f342002dd7b))
* **sessions:** resolve distinct Claude session IDs per pane ([6b99e36](https://github.com/Santiago1916/nictalope/commit/6b99e36bc67841e53af10a88f22fb22cdf6d4565))
* **sessions:** resolve distinct Claude session IDs per pane ([dac701b](https://github.com/Santiago1916/nictalope/commit/dac701b4b9adb10eaaf943ea42d5485cc48b9fe6))

## [0.6.0](https://github.com/Santiago1916/nictalope/compare/v0.5.0...v0.6.0) (2026-12-02)


### Añadido

* **updates:** add opt-in in-app updater with SHA-256 verification ([#93](https://github.com/Santiago1916/nictalope/issues/93)) ([43f20e2](https://github.com/Santiago1916/nictalope/commit/43f20e250ce4457c1fd49ec73cb5e217cb467b51))


### Corregido

* **ide:** create lock file atomically with 0600 mode and 0700 dir ([613b306](https://github.com/Santiago1916/nictalope/commit/613b306c6016ce6aaff049594c82789bc8d39cf8))
* **install:** rename prebuilt binary override to avoid NICTALOPE_BIN ([613b306](https://github.com/Santiago1916/nictalope/commit/613b306c6016ce6aaff049594c82789bc8d39cf8))
* **security:** harden cauce, platform::open, ide, api and plugins ([afccb1e](https://github.com/Santiago1916/nictalope/commit/afccb1e0cafbf49374a9a3ff28efc6173ee28587))


### Documentación

* clarify Linux and Windows beta status in README ([613b306](https://github.com/Santiago1916/nictalope/commit/613b306c6016ce6aaff049594c82789bc8d39cf8))
* convert screenshots in docs/img to webp ([#90](https://github.com/Santiago1916/nictalope/issues/90)) ([47673fa](https://github.com/Santiago1916/nictalope/commit/47673fa6eb8788db3ee18d022702b5aa3d980573))
* **core:** translate docstrings and comments to English (wave 1) ([#95](https://github.com/Santiago1916/nictalope/issues/95)) ([ad74ca8](https://github.com/Santiago1916/nictalope/commit/ad74ca8da600c8f7a12d5da194b2d823394773ec))

## [0.5.0](https://github.com/Santiago1916/nictalope/compare/v0.4.0...v0.5.0) (2026-12-01)


### Añadido

* **browser:** add embedded headless CDP browser for Playwright and localhost ([42ca121](https://github.com/Santiago1916/nictalope/commit/42ca12130839fd71b22888f18a37a5bdcadfccb6))
* **notes:** add project and global Markdown notes with live checklists ([42ca121](https://github.com/Santiago1916/nictalope/commit/42ca12130839fd71b22888f18a37a5bdcadfccb6))
* **tabs:** reorder tabs horizontally and dock them on terminal edges ([42ca121](https://github.com/Santiago1916/nictalope/commit/42ca12130839fd71b22888f18a37a5bdcadfccb6))


### Corregido

* **terminal:** deduplicate echoed pasted image previews on adjacent lines ([42ca121](https://github.com/Santiago1916/nictalope/commit/42ca12130839fd71b22888f18a37a5bdcadfccb6))


### Documentación

* document embedded browser, notes and shortcuts in README and SECURITY ([42ca121](https://github.com/Santiago1916/nictalope/commit/42ca12130839fd71b22888f18a37a5bdcadfccb6))

## [0.4.0](https://github.com/Santiago1916/nictalope/compare/v0.3.0...v0.4.0) (2026-11-30)


### Añadido

* **agents:** brake a pane when its Claude session runs out of budget ([d3af189](https://github.com/Santiago1916/nictalope/commit/d3af189b2a09fe209a4356be652090c0cd054667))
* **agents:** run the repo's verification when an agent ends its turn ([d3af189](https://github.com/Santiago1916/nictalope/commit/d3af189b2a09fe209a4356be652090c0cd054667))
* **agents:** save a checkpoint per agent turn and restore it ([d3af189](https://github.com/Santiago1916/nictalope/commit/d3af189b2a09fe209a4356be652090c0cd054667))
* **agents:** track session tokens and cost for Codex, agy and OpenCode ([#71](https://github.com/Santiago1916/nictalope/issues/71)) ([a984b6b](https://github.com/Santiago1916/nictalope/commit/a984b6b01155e0e9cb0cc7e7f7ffad2bc2d5332d))
* **awake:** make the stay-awake indicator easy to spot ([26196d5](https://github.com/Santiago1916/nictalope/commit/26196d5b9e904d4c26778a4534ac3565ee554760))
* **images:** show bottom thumbnail strip for unsubmitted pastes ([2298109](https://github.com/Santiago1916/nictalope/commit/22981098221b5e6cd542ba0000a23546f4e6c15e))
* **keys:** bind cmd+, to settings and cmd+alt+, to config.toml ([9d2ed08](https://github.com/Santiago1916/nictalope/commit/9d2ed080fce790cdf5ee12ed8698f467ce8df3ef))
* **quick:** slide the quick terminal in and out from the top edge ([26196d5](https://github.com/Santiago1916/nictalope/commit/26196d5b9e904d4c26778a4534ac3565ee554760))
* **quick:** support global shortcuts on Wayland via XDG portal ([#72](https://github.com/Santiago1916/nictalope/issues/72)) ([ef5ccca](https://github.com/Santiago1916/nictalope/commit/ef5cccad5948f13372e9db7e2c15e44fae7da14f))
* **settings:** image preview toggle and ask before losing changes ([7ef44b8](https://github.com/Santiago1916/nictalope/commit/7ef44b83a87cd45e4854601c7f4744bf54e1f76c))
* **sidebar:** add icons-only rail mode for the sidebar ([26196d5](https://github.com/Santiago1916/nictalope/commit/26196d5b9e904d4c26778a4534ac3565ee554760))
* **sidebar:** show the PR cost across all its branches and worktrees ([d3af189](https://github.com/Santiago1916/nictalope/commit/d3af189b2a09fe209a4356be652090c0cd054667))
* **terminal:** add opt-in ligatures and color emoji to the grid ([3b2d50a](https://github.com/Santiago1916/nictalope/commit/3b2d50a4661b998b867b019e6ed5436a89286d27))
* **terminal:** keep pane processes alive in an opt-in PTY daemon ([a458e5d](https://github.com/Santiago1916/nictalope/commit/a458e5d995dbbea17d5ddc0934c51b5d1bcd2d23))
* **terminal:** show kitty graphics protocol and sixel images ([3b2d50a](https://github.com/Santiago1916/nictalope/commit/3b2d50a4661b998b867b019e6ed5436a89286d27))
* **terminal:** show OSC 9, 99 and 777 notifications ([d3af189](https://github.com/Santiago1916/nictalope/commit/d3af189b2a09fe209a4356be652090c0cd054667))
* **welcome:** a four-step tour of what nictalope does today ([26196d5](https://github.com/Santiago1916/nictalope/commit/26196d5b9e904d4c26778a4534ac3565ee554760))
* **window:** system backdrop blur on Windows 11 ([26196d5](https://github.com/Santiago1916/nictalope/commit/26196d5b9e904d4c26778a4534ac3565ee554760))


### Corregido

* **agy:** read permission options by structure in en/es/pt ([26196d5](https://github.com/Santiago1916/nictalope/commit/26196d5b9e904d4c26778a4534ac3565ee554760))
* **api:** hide secrets in the in-app notify toast ([5ad3242](https://github.com/Santiago1916/nictalope/commit/5ad3242ad0e9949917b3115a354a1caa187ccf41))
* **flight:** respect secrets.mask in view while redacting on disk ([9d2ed08](https://github.com/Santiago1916/nictalope/commit/9d2ed080fce790cdf5ee12ed8698f467ce8df3ef))
* **i18n:** unify glossary and idiomatic copy in English and pt-BR ([#64](https://github.com/Santiago1916/nictalope/issues/64)) ([b05ef7b](https://github.com/Santiago1916/nictalope/commit/b05ef7bdc430c21b1516f27153867d12da376b98))
* **i18n:** unify Spanish UI terminology and punctuation ([#68](https://github.com/Santiago1916/nictalope/issues/68)) ([fc72f05](https://github.com/Santiago1916/nictalope/commit/fc72f055fdf5c56b6ee72e4a50f97a776d08fff4))
* **install:** install the macOS app where Spotlight finds it ([#74](https://github.com/Santiago1916/nictalope/issues/74)) ([0932b59](https://github.com/Santiago1916/nictalope/commit/0932b59e52e27be8390a1117cb2706e36d507806))
* **layout:** preserve sidebar side and width in pane shapes ([9d2ed08](https://github.com/Santiago1916/nictalope/commit/9d2ed080fce790cdf5ee12ed8698f467ce8df3ef))
* **pane:** bound PTY side buffers and recording queue ([8df4575](https://github.com/Santiago1916/nictalope/commit/8df457539b2c610d43b1d3f82ea1ccafe5f685e7))
* **pane:** stop the cursor flickering between filled and hollow ([26196d5](https://github.com/Santiago1916/nictalope/commit/26196d5b9e904d4c26778a4534ac3565ee554760))
* **pet:** shrink or wrap pets that do not fit in the strip ([7ef44b8](https://github.com/Santiago1916/nictalope/commit/7ef44b83a87cd45e4854601c7f4744bf54e1f76c))


### Rendimiento

* **flight:** stream incremental JSONL updates and cache timeline ([8df4575](https://github.com/Santiago1916/nictalope/commit/8df457539b2c610d43b1d3f82ea1ccafe5f685e7))
* **images:** bound pasted image thumbnails with LRU eviction ([2298109](https://github.com/Santiago1916/nictalope/commit/22981098221b5e6cd542ba0000a23546f4e6c15e))
* **pane:** batch monospace unicode glyphs into text runs ([2298109](https://github.com/Santiago1916/nictalope/commit/22981098221b5e6cd542ba0000a23546f4e6c15e))
* **render:** stop idle repaints, cache secret scans and free closed panes ([8df4575](https://github.com/Santiago1916/nictalope/commit/8df457539b2c610d43b1d3f82ea1ccafe5f685e7))
* **sessions:** deduplicate background polling and bound caches ([8df4575](https://github.com/Santiago1916/nictalope/commit/8df457539b2c610d43b1d3f82ea1ccafe5f685e7))


### Documentación

* add English README and language switcher ([#66](https://github.com/Santiago1916/nictalope/issues/66)) ([6aea90e](https://github.com/Santiago1916/nictalope/commit/6aea90ee875c5b321a9304fbed0757e45c7bbf10))
* add performance benchmarks and reproduction guide ([8df4575](https://github.com/Santiago1916/nictalope/commit/8df457539b2c610d43b1d3f82ea1ccafe5f685e7))
* audit and update all documentation for v0.4.0 ([5ad3242](https://github.com/Santiago1916/nictalope/commit/5ad3242ad0e9949917b3115a354a1caa187ccf41))
* refresh documentation after v0.3.0 ([#59](https://github.com/Santiago1916/nictalope/issues/59)) ([c22ecd3](https://github.com/Santiago1916/nictalope/commit/c22ecd39e4fa0a59aedde81be9665458718b7377))
* update roadmap and docs for agent usage and Wayland hotkey ([#73](https://github.com/Santiago1916/nictalope/issues/73)) ([45c315e](https://github.com/Santiago1916/nictalope/commit/45c315e8496b3628ed027c0726eff811a2a587a4))

## [0.3.0](https://github.com/Santiago1916/nictalope/compare/v0.2.0...v0.3.0) (2026-11-29)


### Añadido

* **a11y:** let screen readers read the panes and the controls ([b41c954](https://github.com/Santiago1916/nictalope/commit/b41c954586697e028ab318a25f3b2f1c194ba58c))
* **agy:** answer agy permission prompts from the sidebar ([#42](https://github.com/Santiago1916/nictalope/issues/42)) ([b8257f7](https://github.com/Santiago1916/nictalope/commit/b8257f7216394ab5f64829df928fa6df4120603a))
* **api:** let agents drive the terminal from inside a pane ([#38](https://github.com/Santiago1916/nictalope/issues/38)) ([6e768b8](https://github.com/Santiago1916/nictalope/commit/6e768b879feecd47bbe6ec78e248946ffbbb11a4))
* **cauce:** close claimed tasks from the app with their evidence ([#40](https://github.com/Santiago1916/nictalope/issues/40)) ([2eca371](https://github.com/Santiago1916/nictalope/commit/2eca37135732b0e96f943da7bae1d4c36634f6ed))
* **flight:** add a timeline of what the pane's agent did ([b41c954](https://github.com/Santiago1916/nictalope/commit/b41c954586697e028ab318a25f3b2f1c194ba58c))
* **pet:** add eight new pixel-art pets with their own voices ([2509f54](https://github.com/Santiago1916/nictalope/commit/2509f5412a476a16a898c36ea741c43438d5db7a))
* **plugins:** add the Archify plugin ([2509f54](https://github.com/Santiago1916/nictalope/commit/2509f5412a476a16a898c36ea741c43438d5db7a))
* **quick:** add a quick terminal behind a global hotkey ([b41c954](https://github.com/Santiago1916/nictalope/commit/b41c954586697e028ab318a25f3b2f1c194ba58c))
* **secrets:** mask API keys on screen and warn before they leak ([b41c954](https://github.com/Santiago1916/nictalope/commit/b41c954586697e028ab318a25f3b2f1c194ba58c))
* **settings:** add a settings panel with designs, layouts and live preview ([b41c954](https://github.com/Santiago1916/nictalope/commit/b41c954586697e028ab318a25f3b2f1c194ba58c))
* **settings:** add keys vault, schedule and plugins sections ([2509f54](https://github.com/Santiago1916/nictalope/commit/2509f5412a476a16a898c36ea741c43438d5db7a))
* **sidebar:** keep attempts across restarts and warn on full context ([#39](https://github.com/Santiago1916/nictalope/issues/39)) ([aaf581c](https://github.com/Santiago1916/nictalope/commit/aaf581c6e5e04fd0c90264286d29399d35029ad3))
* **sidebar:** show branch, PR, ports and branch cost per pane ([#41](https://github.com/Santiago1916/nictalope/issues/41)) ([2dd80ab](https://github.com/Santiago1916/nictalope/commit/2dd80abd9da30054f3311ddddf73921b92fb38d4))
* **stuck:** flag agents that go in circles in the sidebar ([b41c954](https://github.com/Santiago1916/nictalope/commit/b41c954586697e028ab318a25f3b2f1c194ba58c))
* **terminal:** add OSC 133 shell marks and styled underlines ([#43](https://github.com/Santiago1916/nictalope/issues/43)) ([093a907](https://github.com/Santiago1916/nictalope/commit/093a907b0f3f9b6a49314491e75025f6fb1e9e13))
* **terminal:** show thumbnails of pasted images next to their marker ([2509f54](https://github.com/Santiago1916/nictalope/commit/2509f5412a476a16a898c36ea741c43438d5db7a))
* **ui:** add a shared ui kit with real bold titles ([2509f54](https://github.com/Santiago1916/nictalope/commit/2509f5412a476a16a898c36ea741c43438d5db7a))
* **unattended:** add stay-awake mode and timed agent triggers ([2509f54](https://github.com/Santiago1916/nictalope/commit/2509f5412a476a16a898c36ea741c43438d5db7a))
* **window:** translucent background with optional macOS blur ([b41c954](https://github.com/Santiago1916/nictalope/commit/b41c954586697e028ab318a25f3b2f1c194ba58c))


### Corregido

* **app:** keep agent alerts flowing while the window is hidden ([b41c954](https://github.com/Santiago1916/nictalope/commit/b41c954586697e028ab318a25f3b2f1c194ba58c))
* **keys:** stop next theme and new Claude tab from clashing off macOS ([b41c954](https://github.com/Santiago1916/nictalope/commit/b41c954586697e028ab318a25f3b2f1c194ba58c))
* **security:** harden the agent API, agy prompts and notifications ([#52](https://github.com/Santiago1916/nictalope/issues/52)) ([d5577ac](https://github.com/Santiago1916/nictalope/commit/d5577ac9d321dd02d8f0af4d4f88526ce359a395))


### Documentación

* document epic 006 in the README and roadmap ([2509f54](https://github.com/Santiago1916/nictalope/commit/2509f5412a476a16a898c36ea741c43438d5db7a))
* document epics 004 and 005 in the README and roadmap ([b41c954](https://github.com/Santiago1916/nictalope/commit/b41c954586697e028ab318a25f3b2f1c194ba58c))
* refresh the terminal comparison against develop ([a619433](https://github.com/Santiago1916/nictalope/commit/a619433b76480271627c04abcbee7bb58b35bddf))

## [0.2.0](https://github.com/Santiago1916/nictalope/compare/v0.1.0...v0.2.0) (2026-11-29)


### Añadido

* **attempts:** same prompt to N agents in worktrees and compare ([#31](https://github.com/Santiago1916/nictalope/issues/31)) ([9994486](https://github.com/Santiago1916/nictalope/commit/99944860868ec190888e0b9c7fb81463db443032))
* **bridge:** exact agent status, approvals inbox and real quotas via Claude hooks ([#17](https://github.com/Santiago1916/nictalope/issues/17)) ([262f6ee](https://github.com/Santiago1916/nictalope/commit/262f6ee4250b8c6a82c763b35653893fd018c415))
* **bridge:** feed Codex, agy and opencode into the hook state ([#27](https://github.com/Santiago1916/nictalope/issues/27)) ([2ceb714](https://github.com/Santiago1916/nictalope/commit/2ceb7147a5d914e112a82989bd30828d2ebd5729))
* **cauce:** find sibling sidecars and claim tasks from the sidebar ([#24](https://github.com/Santiago1916/nictalope/issues/24)) ([d64aee6](https://github.com/Santiago1916/nictalope/commit/d64aee6067ab342c7c67dd4981fc14ade81e9810))
* **cauce:** show cauce tasks and pending decisions in the sidebar ([#13](https://github.com/Santiago1916/nictalope/issues/13)) ([9d84fe8](https://github.com/Santiago1916/nictalope/commit/9d84fe84b8b17f06113f0a84d8954e7799933ccf))
* **composer:** write long prompts with [@files](https://github.com/files), a library and history ([#22](https://github.com/Santiago1916/nictalope/issues/22)) ([61556fa](https://github.com/Santiago1916/nictalope/commit/61556faf6522e2100fd85f7ba879e1006e417232))
* **ide:** let Claude Code use nictalope as its IDE ([#28](https://github.com/Santiago1916/nictalope/issues/28)) ([6b21c45](https://github.com/Santiago1916/nictalope/commit/6b21c450907f2ca2e77df971a32688791be9b27a))
* **mcp:** share MCP servers across agents and keep secrets in the keychain ([#16](https://github.com/Santiago1916/nictalope/issues/16)) ([a004025](https://github.com/Santiago1916/nictalope/commit/a004025124b8063501d2c9d8cfe650ed0d098234))
* **orchestrate:** broadcast, prompt queue, relay and project layouts ([#26](https://github.com/Santiago1916/nictalope/issues/26)) ([b13e291](https://github.com/Santiago1916/nictalope/commit/b13e291ece09110df3476c6a3099ca1d2c2d85bb))
* **plugins:** declarative plugins and a Playwright example ([#25](https://github.com/Santiago1916/nictalope/issues/25)) ([c1a0504](https://github.com/Santiago1916/nictalope/commit/c1a0504e72ffd838424d35e78d0369cfd00f32bd))
* **reader:** read the agent's answers as markdown ([#23](https://github.com/Santiago1916/nictalope/issues/23)) ([c0704e3](https://github.com/Santiago1916/nictalope/commit/c0704e37810e68ad49cbb32d1b7af7e674048a15))
* **record:** record panes as asciicast and share session cards ([#29](https://github.com/Santiago1916/nictalope/issues/29)) ([3862532](https://github.com/Santiago1916/nictalope/commit/38625320246dcd80d8aadac308e723526f52c56f))
* **review:** review the agent's diff and send line comments back ([#21](https://github.com/Santiago1916/nictalope/issues/21)) ([cd05cd7](https://github.com/Santiago1916/nictalope/commit/cd05cd753836b9251df7a42e9a9d617b9a24da41))
* saved workflows and a usage metrics panel ([#30](https://github.com/Santiago1916/nictalope/issues/30)) ([191d0a9](https://github.com/Santiago1916/nictalope/commit/191d0a99667c47a0dbb1e1aaf4e54d6965574d28))
* **terminal:** add history search, clickable links, quick select and file drop ([#19](https://github.com/Santiago1916/nictalope/issues/19)) ([d5dc4da](https://github.com/Santiago1916/nictalope/commit/d5dc4da479e329c7caa6431d52ed3a083c2553d4))
* **terminal:** speak the kitty keyboard protocol and report the mouse to TUIs ([#20](https://github.com/Santiago1916/nictalope/issues/20)) ([22a25fc](https://github.com/Santiago1916/nictalope/commit/22a25fc377489b686fefc13cbb876c53bffe3f60))
* **ui:** add a quick search bar and Spanish, English and Portuguese ([#15](https://github.com/Santiago1916/nictalope/issues/15)) ([92becfc](https://github.com/Santiago1916/nictalope/commit/92becfc57c30f76b02e0302fd2bde80f81726e0b))


### Corregido

* **ci:** ignore the squash suffix when checking commit length ([#34](https://github.com/Santiago1916/nictalope/issues/34)) ([e90d473](https://github.com/Santiago1916/nictalope/commit/e90d4735f7db7552f2dc4b2e83e8ac6dacc5f83d))


### Documentación

* add a screenshot gallery to the README ([#18](https://github.com/Santiago1916/nictalope/issues/18)) ([1a0995a](https://github.com/Santiago1916/nictalope/commit/1a0995ac92d86f0100abdf692d0a9597d6f58c94))
* **roadmap:** mark v0.3 and v0.4 as done ([#32](https://github.com/Santiago1916/nictalope/issues/32)) ([6823a6c](https://github.com/Santiago1916/nictalope/commit/6823a6c2fd41b5c3ee23521ade85d37b890aab33))

## [0.1.0] - 2026-11-28

Primera versión pública.

### Añadido
- Vista dividida como en el navegador: arrastrar una pestaña o una sesión del sidebar al terminal, o usar el clic derecho, y devolver un panel a su propia pestaña.
- Perfiles de cuenta: cada perfil junta una cuenta de Claude (`CLAUDE_CONFIG_DIR`), una de GitHub (token de `gh` solo en sus paneles) y una identidad de git. Se elige al abrir la sesión o según la carpeta.
- Etiqueta del perfil en el sidebar y en la barra de estado.
- `NICTALOPE_CONFIG` y `NICTALOPE_DATA_DIR` para usar otra config o carpeta de estado.
- Comparación con otras terminales en `docs/COMPARISON.md` y principios del proyecto en `docs/PRINCIPLES.md`.
- Ramas `main` (producción) y `develop` (desarrollo) protegidas, con code review obligatorio y guía de revisión.
- Sección de instalación completa en el README: requisitos, release, primer uso, actualizar, desinstalar y problemas comunes.
- Reglas de commits (Conventional Commits) con hook local y verificación en PRs, plantillas de issues y PRs, Dependabot y workflow de releases.
- Terminal con pestañas y splits, emulador de `alacritty_terminal`, IME y teclado español seguro.
- Sidebar de agentes con estado Working / Waiting / Done, búsqueda, filtros y notificaciones de macOS.
- Tokens por sesión de Claude Code y retomado de conversaciones con `claude --resume`.
- Mascotas en pixel art que reaccionan a los agentes, también dibujadas por el usuario.
- Bienvenida, sugerencias con acción de un clic y vista previa de temas en vivo.
- 8 temas, con el negro minimalista por defecto; config TOML con recarga en caliente.
- Aviso de nuevas versiones (opt-out), confirmación de pegado de varias líneas y control de OSC 52.
- `scripts/install.sh` arma e instala `nictalope.app` con ícono.

- Funciona en macOS (Apple Silicon e Intel), Linux y Windows. En Linux/Windows los atajos usan Ctrl+Shift y Ctrl+C interrumpe salvo que haya selección. Instaladores para cada sistema, releases con paquetes para los tres y CI en los cuatro.
- Versionado automático con release-please y etiquetado automático de PRs por área.

### Corregido
- Abierta desde una terminal con Claude Code, nictalope heredaba sus variables internas y los `claude` de los paneles no guardaban la conversación (sin tokens ni retomado). Ahora se limpian al arrancar.
- Al retomar una conversación, el redibujado inicial ya no marca la sesión como terminada ni dispara una notificación falsa.
