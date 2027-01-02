# Changelog

## [0.11.0](https://github.com/vicanso/cyberapi/compare/v0.10.0..v0.11.0) - 2027-01-02

### ⛰️  Features

- *(api)* Add API lifecycle status, custom tags, filtering, and OpenAPI sync - ([6fa0bb4](https://github.com/vicanso/cyberapi/commit/6fa0bb4e00e73c95e6149459dae1617cb369fd81))
- *(auth)* Add login session management and admin session revocation - ([9c6873e](https://github.com/vicanso/cyberapi/commit/9c6873e1e8f06f98397d4319baa3195de50a4a30))
- *(cli)* Support running server projects directly via MCP tokens - ([2f398ae](https://github.com/vicanso/cyberapi/commit/2f398ae7fd5f2dcfadc771b95e3b39594492e291))
- *(collab)* Add lightweight change reviews for server projects - ([369ada1](https://github.com/vicanso/cyberapi/commit/369ada15150dbf28ab03c91d5bc0891894102413))
- *(docs)* Expand g()/get() response refs into readable placeholders and descriptions - ([4d2b48a](https://github.com/vicanso/cyberapi/commit/4d2b48a0735d4a8617f8b383a6f50a9962defc6b))
- *(load)* Add ramp-up, run-plan scenarios, sampled assertions, CSV export, and 200 concurrency - ([0f6a9e6](https://github.com/vicanso/cyberapi/commit/0f6a9e6633f9262516f669e12a62be491a4b0288))
- *(net)* Add custom host mappings (--resolve) for desktop and CLI - ([c69c21f](https://github.com/vicanso/cyberapi/commit/c69c21f9a45cbdb08f8d18ebe22ec79a7ef8a2ff))
- *(runner)* Add saved run plans with custom step ordering and skip conditions - ([e31a9ca](https://github.com/vicanso/cyberapi/commit/e31a9ca8dab9829f02f4c9df2175aa052efb08c0))
- *(schema)* Add project shared JSON Schema components with $ref resolution and OpenAPI sync - ([e49a6b7](https://github.com/vicanso/cyberapi/commit/e49a6b706ba4bf73a7419830486361d5e48a28a3))
- *(ui)* Apply Apple design polish, fluid springs, scroll bounce, and Round 13 inspection log - ([52066a8](https://github.com/vicanso/cyberapi/commit/52066a877e3467d88b0001686c5a7755e2dc41d0))
- *(ui)* Complete list press feedback, CJK ellipsis coverage, and Round 12 inspection log - ([aad1af9](https://github.com/vicanso/cyberapi/commit/aad1af9841dac7e24eb7bd587233394c7cf26443))
- *(ui)* Unify secondary sub-toolbars and list actions on compact control tier - ([5e9e82a](https://github.com/vicanso/cyberapi/commit/5e9e82a98ebcc20e8d604ade4bccf3833a654ecb))
- *(ui)* Unify control heights across forms, dialogs, and compact toolbars - ([55bcfbe](https://github.com/vicanso/cyberapi/commit/55bcfbe4cd506e2b46a2fcb823f5eb40a51e6986))
- *(ui)* Scale dialogs in rems, wrap secondary toolbars, balance modal footers, and polish password focus - ([0576e8a](https://github.com/vicanso/cyberapi/commit/0576e8aa3989268218af59e452a52523e6f8401e))
- *(ui)* Refine docs fields table, align JSON tree keys, wrap gRPC toolbar, and polish auth/password controls - ([52db709](https://github.com/vicanso/cyberapi/commit/52db70966f81c245d825eb42d97bc38957bc22b2))
- *(ui)* Align event stream columns, scale completion popups and admin tables, and finish CJK ellipsis - ([d16a511](https://github.com/vicanso/cyberapi/commit/d16a5118f2fa895add07a72eb30c8f35b42b24f5))
- *(ui)* Scale secondary table columns in rems, wrap dialog bodies, and complete CJK ellipsis coverage - ([839d3e7](https://github.com/vicanso/cyberapi/commit/839d3e77f7a81b68f8a1c04fe65dc34453276933))
- *(ui)* Polish secondary controls, unify CJK ellipsis truncation, and stack narrow assertions - ([47398e2](https://github.com/vicanso/cyberapi/commit/47398e232c7b42ad91040beb0dbf70617b8cf039))
- *(ui)* Enlarge click targets, refine visual hierarchy, and calibrate dark surfaces - ([b563061](https://github.com/vicanso/cyberapi/commit/b56306113943479f0cb1e0b12d482537b5ae5064))

### 🐛 Bug Fixes

- *(ui)* Align same-row toolbar heights and wrapping across body, docs, and run plan views - ([ef3a752](https://github.com/vicanso/cyberapi/commit/ef3a7523c5c0b33bb5abe59360f54e67aad1bcab))
- *(ui)* Scale remaining modal widths and labels in rems with narrow-viewport clamping - ([bcc3f85](https://github.com/vicanso/cyberapi/commit/bcc3f8538a30c3a2390b0ab54f36a0cf1f7c2d98))
- *(ui)* Unify modal footer close button sizing and hierarchy across dialogs - ([5fa2aff](https://github.com/vicanso/cyberapi/commit/5fa2aff1ce25df11338621dc87f109ceda211fe4))
- Fix workflow - ([554a428](https://github.com/vicanso/cyberapi/commit/554a42819966d3dd4996611a7bbd2c90b41ae8f1))

### 🚜 Refactor

- Split oversized modules ahead of roadmap features - ([722a408](https://github.com/vicanso/cyberapi/commit/722a4083ac2017b0ff702d12d2c001c552efd79c))

### ⚡ Performance

- *(web)* Fingerprint icon directory for immutable caching - ([67aa712](https://github.com/vicanso/cyberapi/commit/67aa71294bde7ba580a2b90d2660958c4c596227))
- *(web)* Precompress assets with brotli, fingerprint bundle filenames, and drop embedded about icon - ([d3ac0a5](https://github.com/vicanso/cyberapi/commit/d3ac0a5ce0e7e855785ec10fcd2e4ec7c43444d1))

### ⚙️ Miscellaneous Tasks

- *(dist)* Add Windows ARM64 desktop packaging and distribution manifests - ([e5a0368](https://github.com/vicanso/cyberapi/commit/e5a036895c5f2a50c24d34d6bd93fae5880ab2c8))

## [0.10.0](https://github.com/vicanso/cyberapi/compare/v0.9.1..v0.10.0) - 2026-12-26

### ⛰️  Features

- *(code)* Add Kotlin OkHttp, Dart, Ruby, PowerShell, and wget generators - ([08a4c29](https://github.com/vicanso/cyberapi/commit/08a4c29cb27a67343e9dce7a1fb44c8e3d5b6704))
- *(collab)* Add per-API comments and @username mentions on server projects - ([519c4e9](https://github.com/vicanso/cyberapi/commit/519c4e93ccb0f60856da90b5dcb65740bd763071))
- *(collab)* Add active-API teammate presence indicator on shared projects - ([3304fd7](https://github.com/vicanso/cyberapi/commit/3304fd726fe22d01fc906ef265ac8c206f452887))
- *(desktop)* Support default gpui and optional gpui-fast modes - ([12d6a72](https://github.com/vicanso/cyberapi/commit/12d6a728f79897b749ae8dc8049431423de9065f))
- *(editor)* Show multi-layer variable resolution chain in hover preview - ([64cfc95](https://github.com/vicanso/cyberapi/commit/64cfc9510fa2abcb73294ef4101552df12b5b662))
- *(editor)* Highlight unresolved template variables before sending - ([ec7719e](https://github.com/vicanso/cyberapi/commit/ec7719efba74032379fc29b784df84bf85ab89cf))
- *(editor)* Support jsonl, relaxed json, and best-effort body formatting - ([fbbf9a2](https://github.com/vicanso/cyberapi/commit/fbbf9a20f33bd994f68a25e08c85933581169e57))
- *(history)* Add cross-project global history drawer with multi-dimensional filters - ([802fff9](https://github.com/vicanso/cyberapi/commit/802fff9225b960d20129b5c02ad584da49be80c0))
- *(http)* Stream oversized desktop HTTP responses to disk - ([d5f1288](https://github.com/vicanso/cyberapi/commit/d5f12880a3c51d8b27c33693368f66667a8b658c))
- *(import)* Add Paw / RapidAPI and GraphQL SDL importers - ([cdb8236](https://github.com/vicanso/cyberapi/commit/cdb82364eb3580bd37ae22462a9a45cd45ab396c))
- *(oauth)* Add private_key_jwt client auth and device authorization grant - ([9cf7f81](https://github.com/vicanso/cyberapi/commit/9cf7f81f5bd571374d2717daf2e4d773dafaf3e7))
- *(projects)* Allow restricting deletion of synced items to managers ([#103](https://github.com/vicanso/cyberapi/issues/103)) - ([f6217f6](https://github.com/vicanso/cyberapi/commit/f6217f6f01696a8add1c64e539840ac61b177320))
- *(request)* Support request body on GET ([#110](https://github.com/vicanso/cyberapi/issues/110)) - ([a25b66d](https://github.com/vicanso/cyberapi/commit/a25b66d1307e94f62fc49fc91691604bba00ebb3))
- *(secrets)* Add desktop-only 1Password op() template function - ([e8aa7d9](https://github.com/vicanso/cyberapi/commit/e8aa7d9cf48446039e03b4cafb860fbe26d370d2))
- *(send)* Auto-execute missing prerequisite APIs referenced in templates - ([2f2fa47](https://github.com/vicanso/cyberapi/commit/2f2fa47c68cb2d920958b1cca661fbfd9df12166))
- *(sync)* Add item-level three-way merge for server project conflicts - ([8d167d7](https://github.com/vicanso/cyberapi/commit/8d167d7971be2465dcd93b84d73e878004e6f443))
- *(web)* Sync browser url hash for project and api deep links - ([337e0cc](https://github.com/vicanso/cyberapi/commit/337e0cc33ef599991ac928e7530661aa5b2a7ce8))
- *(workspace)* Add collapsible tree sidebar, vertical split mode, and 720px min width - ([6e7b9b3](https://github.com/vicanso/cyberapi/commit/6e7b9b3629a01d2619affb0eae7f815d1b6da753))
- Support variable resolution and completion in URL paths and parameters ([#109](https://github.com/vicanso/cyberapi/issues/109)) - ([21decd4](https://github.com/vicanso/cyberapi/commit/21decd4310ea8116d86ce71bae156be8a2208a25))

### 🐛 Bug Fixes

- *(editor)* Keep Send button and KV columns legible on ultra-narrow 18px panes - ([0b72edc](https://github.com/vicanso/cyberapi/commit/0b72edcd09dcc30e887b0c599a8db8ee7fe8e18c))
- *(history)* View historical responses without overwriting active request draft - ([6dccf19](https://github.com/vicanso/cyberapi/commit/6dccf193d66e425ab7469a201382a5e1ca6c6090))
- *(response)* Compact status badge and action buttons on narrow summary bar - ([ca27da5](https://github.com/vicanso/cyberapi/commit/ca27da5c16c44d89217dc92e6c10a0ce3c2a8cba))

### 🚜 Refactor

- *(response)* Split response_panel into focused submodules - ([c9be618](https://github.com/vicanso/cyberapi/commit/c9be6188eecb6421dd843ebbd60d86f8abecc48d))
- *(workspace)* Split workspace state and request editor into submodules - ([5caaed1](https://github.com/vicanso/cyberapi/commit/5caaed1ccc0551502a971b176fc958e45c2a6a00))

### 📚 Documentation

- *(features)* Update bilingual feature docs for UX and send improvements - ([1160dae](https://github.com/vicanso/cyberapi/commit/1160daef1f816f97b2f6dc8c4b285aca587e591d))

### ⚡ Performance

- *(ai-stream)* Cache completed markdown blocks during live response streaming - ([82539e8](https://github.com/vicanso/cyberapi/commit/82539e800191545be00b9320ceebd5d93aa59ca0))
- *(http)* Reuse pooled connections in load tests and batch runs - ([9cea2b6](https://github.com/vicanso/cyberapi/commit/9cea2b6640aab6ceaf8f966c229f79da3d98fab1))
- *(script)* Optimize QuickJS sandbox bootstrap and pool bridge script workers - ([839b5c8](https://github.com/vicanso/cyberapi/commit/839b5c8b43d57be2e1a0815498b4ccd5fb97f140))
- *(wasm)* Slim cyberapi-web and script-worker release bundles - ([2cc5ef5](https://github.com/vicanso/cyberapi/commit/2cc5ef5f7b4567cb5f497f958ee480e700acb381))
- *(web)* Enable immutable caching for fingerprinted assets and add boot progress bar - ([f2abeb5](https://github.com/vicanso/cyberapi/commit/f2abeb509495e036afabdd58ad4a98f15c9485d9))

### ⚙️ Miscellaneous Tasks

- *(ci)* Use gcc-toolset-13 in AlmaLinux 8 build container - ([cdc3ebe](https://github.com/vicanso/cyberapi/commit/cdc3ebea5f01dddac6fe62817fa131aacb50bee9))
- *(ci)* Lower Linux desktop GUI glibc baseline to 2.28 ([#106](https://github.com/vicanso/cyberapi/issues/106)) - ([082458c](https://github.com/vicanso/cyberapi/commit/082458c694fa0c1a51405282758d35132d776970))
- *(dist)* Add Arch Linux AUR and Flathub packaging manifests - ([b84c5fa](https://github.com/vicanso/cyberapi/commit/b84c5fa3f9893c4228c02778a64f03ba0a74d091))
- *(windows)* Add Windows lint, tests, and startup render smoke check - ([0e5388b](https://github.com/vicanso/cyberapi/commit/0e5388b5c0f932f65e8819918f7272ee20e50b29))

### Ui

- *(desktop)* Add dashboard arrow-key navigation, rem scaling, localized mac menus, and adaptive http threads - ([423ef10](https://github.com/vicanso/cyberapi/commit/423ef104cf7c62afd5d01d95d1af68516ff88a25))

### Ux

- *(editor)* Disambiguate Base URL picker, label GraphQL operation, and streamline KvEditor - ([2bd5729](https://github.com/vicanso/cyberapi/commit/2bd5729ed6c813b3946f025bff13208b5c8e89ac))

## [0.9.1](https://github.com/vicanso/cyberapi/compare/v0.9.0..v0.9.1) - 2026-12-21

### 🐛 Bug Fixes

- *(windows)* Upgrade gpui-kit to 1.1.0 to resolve startup frame freeze ([#108](https://github.com/vicanso/cyberapi/issues/108)) - ([7fe9d59](https://github.com/vicanso/cyberapi/commit/7fe9d59fb1c442e348a59dc90ee6e3578bcfb6fb))

## [0.9.0](https://github.com/vicanso/cyberapi/compare/v0.8.0..v0.9.0) - 2026-12-20

### ⛰️  Features

- *(script)* Migrate cyberapi-script to rquickjs 0.15 and upgrade workspace deps - ([8d238ff](https://github.com/vicanso/cyberapi/commit/8d238ffeca16bae6b63516f80a18782d7d0bfbb7))
- *(web)* Add lazy WASI QuickJS script worker and update web bundle pipeline - ([b4b7689](https://github.com/vicanso/cyberapi/commit/b4b768906c55924f063d7b5bcaace8ec48b9c501))
- Add LLM-friendly Copy Markdown support across workspace, HTML docs, and bridge - ([dd9954b](https://github.com/vicanso/cyberapi/commit/dd9954b1ac0806033030983dff9bafb3f022fb1e))
- Add server-side scheduled OpenAPI source auto-sync - ([1ceec0d](https://github.com/vicanso/cyberapi/commit/1ceec0d805c5d39418b8be9d22f28098b1e9c2e5))

### 🐛 Bug Fixes

- *(script)* Separate QuickJS bytecode op budget from RegExp backtracking - ([e6650e4](https://github.com/vicanso/cyberapi/commit/e6650e40d8d0344735452b1301470d6a764a2359))
- *(ui)* Polish exported html docs font stack, focus-visible, and drawer (R5-12) - ([f96680d](https://github.com/vicanso/cyberapi/commit/f96680d3225280997ae89600cdddcb62bc074796))
- *(ui)* Add accessibility labels on element menus and fast route fade (R5-11) - ([5a0e39c](https://github.com/vicanso/cyberapi/commit/5a0e39c46093aff5ad7daf92c38ae78933054c43))
- *(ui)* Refine settings typography/radius and truncate apart titlebar (R5-10) - ([a2e55fe](https://github.com/vicanso/cyberapi/commit/a2e55fe3fceffc0bc3c51b60e4686ab4d2e6424e))
- *(ui)* Raise vibrancy muted contrast and add selected press wash (R5-09) - ([f3837e1](https://github.com/vicanso/cyberapi/commit/f3837e1a9a19552cfc3632b6d5c18f2f5b7e9950))
- *(ui)* Add horizontal scroll edge fade masks to tabs and pins (R5-08) - ([172dcf3](https://github.com/vicanso/cyberapi/commit/172dcf35b499ae3a15582c3330f24af5e528c24f))
- *(ui)* Elevate dark side drawer and add dashboard vibrancy layers (R5-07) - ([2eb5b72](https://github.com/vicanso/cyberapi/commit/2eb5b72cd812cd356c4c30d4a89139203fbd1836))
- *(ui)* Preserve drag grab offsets and part neighbors with springs (R5-06) - ([9471501](https://github.com/vicanso/cyberapi/commit/94715010c7f89be1c2c964ec6c1e891aa266a5d0))
- *(ui)* Add ScrollBounce and palette scrollbar while preserving scroll handles (R5-05) - ([a864eff](https://github.com/vicanso/cyberapi/commit/a864eff82dac4faa2bf7310d62f48d2d55192273))
- *(ui)* Style destructive actions and production confirm with danger semantics (R5-04) - ([a875216](https://github.com/vicanso/cyberapi/commit/a875216cfe71fe267b15f4e5962b218f532c3ab1))
- *(ui)* Drive side drawer with interruptible spring and fade shadow (R5-03) - ([df2bde8](https://github.com/vicanso/cyberapi/commit/df2bde884b346cdd1b8473b85d40415656ebd33e))
- *(ui)* Reveal inline confirmations smoothly and scroll settings into view (R5-02) - ([adf7b41](https://github.com/vicanso/cyberapi/commit/adf7b417e3bfd253a95d7ab0534204da78d538fe))
- *(ui)* Scale palette, pins, and tree rows with font size (R5-01) - ([2704829](https://github.com/vicanso/cyberapi/commit/2704829bbd96309ea118151ac21e295a31e9a9a5))
- *(ui)* Wrap workspace titlebar sync and env controls with stop_titlebar_drag ([#107](https://github.com/vicanso/cyberapi/issues/107)) - ([f0aad3c](https://github.com/vicanso/cyberapi/commit/f0aad3c08ca6bde4465437f351f4867715836c49))

### 📚 Documentation

- *(ui)* Record Round 5 Apple Design UI inspection log - ([6485f66](https://github.com/vicanso/cyberapi/commit/6485f66468949b6ec5735606178b2e7957e66862))

### ⚡ Performance

- Cut memory usage and accelerate JSON, diff, search, store, and script paths - ([9de979a](https://github.com/vicanso/cyberapi/commit/9de979a0bcf15e9f769a59be83cd42a98af8d7b3))

### ⚙️ Miscellaneous Tasks

- *(ci)* Configure wasi-sdk 35.0, macOS SDK alignment, and QuickJS docs - ([16d9a62](https://github.com/vicanso/cyberapi/commit/16d9a6258b9debd385f13288ca939e1516399f11))
- *(ci)* Free macOS disk space, pad HFS+ DMG size, and cross-compile x86_64 on macos-latest - ([6d20a56](https://github.com/vicanso/cyberapi/commit/6d20a5663613b954071c43afa666f3b1a8fdd2e3))
- *(macos)* Skip unused cargo-bundle DMG and retry hdiutil create - ([77e20df](https://github.com/vicanso/cyberapi/commit/77e20dfe87ba48f2d0df3ee54ecfb17306b62c86))
- Upgrade gpui-kit to 0.13.0 and update workspace dependencies - ([ca41e61](https://github.com/vicanso/cyberapi/commit/ca41e61493ccf45071b2386e11f16d9c17e21815))

## [0.8.0](https://github.com/vicanso/cyberapi/compare/v0.7.0..v0.8.0) - 2026-12-12

### ⛰️  Features

- *(A12)* Add run records with two-run diff and JUnit/HTML export - ([2871182](https://github.com/vicanso/cyberapi/commit/28711826223f138d80e1528ef5bdd7532e7ed9b7))
- *(A13)* Add project and folder shared scripts for templates and sandbox - ([4fb3eea](https://github.com/vicanso/cyberapi/commit/4fb3eea74de899870cbc6cd3f2b7b7fb418f792e))
- *(A5)* Add pre/post scripts with Boa sandbox, persisted runtime variables, and console panel - ([ba70a25](https://github.com/vicanso/cyberapi/commit/ba70a25bc3da0a2692c8519ae35512e7cd43cebf))
- *(A5b)* Run monitor and MCP scripts in isolated bridge worker sandbox - ([6bcca60](https://github.com/vicanso/cyberapi/commit/6bcca60c648d2475f4125144c00a13f3fd6d0bdf))
- *(B12)* Add deterministic YAML directory format export, diff-preview import, and CLI run - ([80e58ac](https://github.com/vicanso/cyberapi/commit/80e58ac08dc420e8beb53e1f448aed84768931f7))
- *(G10, G9b)* Add post-deployment self-check and git mirror import - ([840333d](https://github.com/vicanso/cyberapi/commit/840333d429ffde096036f35a170d7d15198e549f))
- *(G7)* Add scheduled monitors with encrypted credentials and webhook channels - ([b0163f0](https://github.com/vicanso/cyberapi/commit/b0163f00e03765ddcbfbe83634633574fdb38ef8))
- *(G9)* Add one-way bridge git mirror with DB leader lock and unpushed version status - ([374723c](https://github.com/vicanso/cyberapi/commit/374723c661d0dea6e4afea5cb83008198e0dccb7))
- *(H3)* Add opt-in contextual AI actions with preview and bridge proxy - ([a1b0140](https://github.com/vicanso/cyberapi/commit/a1b0140724ea3a54c0469f1c0fbc82c228064cca))
- *(R16a)* Add project sync change notifications and version diff deep links - ([52ebd03](https://github.com/vicanso/cyberapi/commit/52ebd03d089bba80e2a7257483819436af436bae))
- *(R19)* Support optional per-project cookie jar isolation - ([98477e8](https://github.com/vicanso/cyberapi/commit/98477e84fc477519940a75cafb8ae7800a6d1fd7))
- *(R3)* Add standalone Markdown documentation export and copy-as-Markdown - ([47df8ca](https://github.com/vicanso/cyberapi/commit/47df8caf412e887011bf38a19ade5b4fdbfa2bed))
- *(R4)* Add per-environment palette colors across workspace, apart window, and importers - ([a2524a3](https://github.com/vicanso/cyberapi/commit/a2524a3e4f2242fbb0d263e6d76e0627451c4bcd))
- *(R6)* Add load test charts, HTML/JSON report export, and quick entry points - ([466e0f1](https://github.com/vicanso/cyberapi/commit/466e0f106e7cd9bf5b632a7bbe4461d2ecaf324f))
- *(R8)* Add schema/faker dynamic mock, condition matching, and delay/status simulation - ([dd83a53](https://github.com/vicanso/cyberapi/commit/dd83a53dc00720df73b52be4769878c4052ff822))
- *(ui)* Refine materials, motion, side drawers, and direct manipulation - ([aa5fa78](https://github.com/vicanso/cyberapi/commit/aa5fa7849a25dd43e899931153b7f5b1a69fe8d7))
- Highlight the web editors with syntect ([#102](https://github.com/vicanso/cyberapi/issues/102)) - ([667a557](https://github.com/vicanso/cyberapi/commit/667a557f0fa487c944e2c67542d1d869b8de1a00))
- Copy as cURL one option a line ([#101](https://github.com/vicanso/cyberapi/issues/101)) - ([56c08e1](https://github.com/vicanso/cyberapi/commit/56c08e17e1d62035a937eb59bf6465ced0cdc1dc))
- Add AI LLM streaming aggregation view for SSE responses - ([b7d2538](https://github.com/vicanso/cyberapi/commit/b7d253861ec4b5fe60096d3ee988f353747a6e80))
- Allow copying and selecting saved examples in Docs tab ([#100](https://github.com/vicanso/cyberapi/issues/100)) - ([63dddd1](https://github.com/vicanso/cyberapi/commit/63dddd1ac6f0540e9e81550775623940b55c2316))

### 🐛 Bug Fixes

- *(ui)* Compact request bar and response summary in narrow columns - ([3a95d56](https://github.com/vicanso/cyberapi/commit/3a95d56dc95a4ee2ae267dcdc936dcb8e821d671))

### 📚 Documentation

- *(A5)* Complete scripts-design.md specification - ([e53cc51](https://github.com/vicanso/cyberapi/commit/e53cc51ec0d35e3a31c085ae128fd02fbe5ceee9))
- *(A5-spike)* Benchmark Boa wasm size, runtime limits, and CryptoJS shim - ([de181c9](https://github.com/vicanso/cyberapi/commit/de181c9bd4abe06234f45af4e98e43d87d694aba))
- Add CONTEXT.md, ADRs 0001-0003, and D-positioning roadmap - ([ac86646](https://github.com/vicanso/cyberapi/commit/ac86646439e483009780edc54b6f985b580dc2d5))
- Highlight AI SSE view, dynamic mock, load charts, and Markdown docs - ([36d1947](https://github.com/vicanso/cyberapi/commit/36d194736a49ee1415d39ab315bf0a63ffed7fe3))

### ⚡ Performance

- *(PERF-17)* Add web wasm zstd size budget and CI check - ([db746cf](https://github.com/vicanso/cyberapi/commit/db746cf3607334160bed03cb64a81ebdea3db049))

### ⚙️ Miscellaneous Tasks

- *(DIST-1)* Automate Homebrew tap, Scoop bucket, and winget manifests on release - ([8113322](https://github.com/vicanso/cyberapi/commit/81133229089e3225d78b75eb5e91cf692341d87b))
- *(ci)* Lower Linux cyberapi-cli and bridge glibc baseline to 2.28 - ([a404570](https://github.com/vicanso/cyberapi/commit/a4045708008eb34950c8223c3f93b8f03ef4ef5d))
- Drop flaky Microsoft apt repo before apt-get update - ([44fa612](https://github.com/vicanso/cyberapi/commit/44fa61241e4b2882831101acfaabf5847087fc43))
- Silence unused keyring dependency warning in debug builds - ([a96ce7f](https://github.com/vicanso/cyberapi/commit/a96ce7f22d24fb7e4147bf3afec777beacf6a3fb))

## [0.7.0](https://github.com/vicanso/cyberapi/compare/v0.6.3..v0.7.0) - 2026-11-26

### ⛰️  Features

- *(C4)* Add AWS SigV4 authentication (MODEL 25) - ([9acfae3](https://github.com/vicanso/cyberapi/commit/9acfae3e28f0085602a98c7a195804f259a1e51b))
- *(F17)* Responsive HTML docs and single-file HTML export - ([0d0f4d3](https://github.com/vicanso/cyberapi/commit/0d0f4d345132f92fd1232c2102573d715cb4283f))
- *(F18)* Encrypt local sensitive values with per-machine master key - ([ea4fb7c](https://github.com/vicanso/cyberapi/commit/ea4fb7ce5f21b6282165f985b58ea5a1690f83e5))
- *(M1)* Add import report for unimported scripts, templates, auth, and bodies - ([c80e343](https://github.com/vicanso/cyberapi/commit/c80e343beb28eccd5d74f7b0bdda42378fcd43a7))
- *(M2)* Apply extractions to manual sends and show missing-extraction prompt - ([219a5c3](https://github.com/vicanso/cyberapi/commit/219a5c351863ac6ee8c0246882467cb957eb5aa3))
- *(M3)* Convert common Postman, Bruno, and Insomnia scripts to assertions and extractions - ([5f9c52c](https://github.com/vicanso/cyberapi/commit/5f9c52ccd4af56320213b56246d222ce644de5d2))
- *(R1)* Add binary/file request body across core, UI, importers, and code export - ([02f80b7](https://github.com/vicanso/cyberapi/commit/02f80b7bf37105da4f9fb795553c5f98d41a88e1))
- *(R11)* Add HAR and .http project and folder export - ([43cb8e3](https://github.com/vicanso/cyberapi/commit/43cb8e3b3f51f0b517e9df3b6ee7ce0acb14742f))
- *(R12)* Add Apidog project importer - ([2efa905](https://github.com/vicanso/cyberapi/commit/2efa905a177ccaf210167f918f8a366ac25089f4))
- *(R12)* Add Yaak export importer - ([2a63ad8](https://github.com/vicanso/cyberapi/commit/2a63ad877e122d85a32457b19cb2c0772fc11dc4))
- *(R12)* Add Thunder Client collection and environment importer - ([adf2f3d](https://github.com/vicanso/cyberapi/commit/adf2f3dd64a78ea14b26ed3c5b9432f79fb34aec))
- *(R2)* Read system proxy and PAC on desktop - ([d09d64d](https://github.com/vicanso/cyberapi/commit/d09d64df33eb36f8359a2b0cecb1df313413836e))
- *(R3)* Add Postman Faker dynamic variables and Chinese data generators - ([b293f0d](https://github.com/vicanso/cyberapi/commit/b293f0d62c3d2b1cb9a77fd0a5c92c4b269e73bb))
- *(R6)* Add JWT Bearer auth and OAuth 2.0 Implicit grant (MODEL 26) - ([3cc9b7b](https://github.com/vicanso/cyberapi/commit/3cc9b7bd4b5c8be0692cb286d772f56e0683828e))
- *(UI-8)* Toggle KvEditor row enabled state with Ctrl+/ (Cmd+/) - ([518846f](https://github.com/vicanso/cyberapi/commit/518846f1b056ac10346be7dbaa29c3dbfe81db1a))
- *(UI-9)* Preview resolved variable values and source layers in request editor - ([79723c2](https://github.com/vicanso/cyberapi/commit/79723c2e0c241db9298b3d67a202764ae639a509))
- Reorder tabs by stable top-5 frecency and align tab bar with zedis - ([d762d1a](https://github.com/vicanso/cyberapi/commit/d762d1adfb084799aaec5d551d3bb0122a49b89f))
- Add UI and editor font selection in desktop settings ([#97](https://github.com/vicanso/cyberapi/issues/97)) - ([2433410](https://github.com/vicanso/cyberapi/commit/2433410d1c1aabb9eb48c5adb3665e2052d1f70a))

### 🐛 Bug Fixes

- *(ui)* Resolve round 1 desktop UI/UX inspection issues - ([6c74a68](https://github.com/vicanso/cyberapi/commit/6c74a68b26e203703319e0091e91969734ef1056))
- *(web)* Use llvm-ar on macOS web-bundle and resolve QA issues - ([b0d1183](https://github.com/vicanso/cyberapi/commit/b0d11837253ece52abdbfb696296b69a1dafb48a))

### 📚 Documentation

- Update demo - ([ba8b1a0](https://github.com/vicanso/cyberapi/commit/ba8b1a0aa5b9e632a50854bc97e95d2b140818d6))
- Add migration batch to issue-plan - ([1778577](https://github.com/vicanso/cyberapi/commit/1778577633a71985538db943b10bf466da826717))
- Add C4 and F18 to issue-plan - ([61813e8](https://github.com/vicanso/cyberapi/commit/61813e8e6b284dcacb222f171adc29a03b2a73da))

### ⚙️ Miscellaneous Tasks

- *(MAINT-1)* Upgrade jsonwebtoken to 10.4.0 and bump crypto-bigint/ctutils - ([d0c3bf0](https://github.com/vicanso/cyberapi/commit/d0c3bf057c3d4b940114975af0c6c3a23ec1b329))
- Upgrade Rust toolchain to 1.100.0 - ([319edfe](https://github.com/vicanso/cyberapi/commit/319edfece3331259822a6ae3a73de362a110ef63))
- Update workspace dependencies (jsonwebtoken 12, jsonschema 0.63, zip 9.8, etc.) - ([e8ecba0](https://github.com/vicanso/cyberapi/commit/e8ecba0a27ed4be11e31a968291f090e34c13fcc))
- Upgrade gpui-kit to 0.11.0 - ([f0b172a](https://github.com/vicanso/cyberapi/commit/f0b172a26c0dc6bbe8708d3d2b4cbb4680657b2d))
- Ignore .agents, gate PREFS_COUNT_SCOPE, and create logs dir before init - ([faf76f6](https://github.com/vicanso/cyberapi/commit/faf76f6b78417f2a0cc8bef1236cc9c716e25f8c))

## [0.6.3](https://github.com/vicanso/cyberapi/compare/v0.6.2..v0.6.3) - 2026-11-18

### 🐛 Bug Fixes

- *(store)* Run TursoStore on a 4 MB worker thread to prevent stack overflow - ([8244a11](https://github.com/vicanso/cyberapi/commit/8244a11449d9496b1e60e96cc6a306893e9dffd3))
- Prevent titlebar drag area from intercepting control clicks ([#96](https://github.com/vicanso/cyberapi/issues/96)) - ([f618085](https://github.com/vicanso/cyberapi/commit/f61808540705e78f0d835a576e550b01fa658440))

### 🚜 Refactor

- Replace chrono with jiff - ([f89566a](https://github.com/vicanso/cyberapi/commit/f89566a7188b84b319b31a61d766df601718815f))

## [0.6.2](https://github.com/vicanso/cyberapi/compare/v0.6.1..v0.6.2) - 2026-11-16

### ⛰️  Features

- Add titlebar update popover, about dialog, default pretty JSON, and URL query mode - ([4476a6e](https://github.com/vicanso/cyberapi/commit/4476a6e0e5698e400917920cb6afd7b3fef22114))

### 🐛 Bug Fixes

- *(store)* Guard json_extract in api_heads against malformed JSON - ([a4f2549](https://github.com/vicanso/cyberapi/commit/a4f2549e248ea49a01bcd4d01f1ede3fb51894ca))
- Open the shortcuts dialog ([#93](https://github.com/vicanso/cyberapi/issues/93)) and correct run data (#94, #95) - ([c851de5](https://github.com/vicanso/cyberapi/commit/c851de5580da3708d8b82ede1454ae82b44771f3))

### ⚡ Performance

- Skip unchanged online docs and shrink the page's first load - ([c513e4c](https://github.com/vicanso/cyberapi/commit/c513e4c82cf952bbe449130cef1ab5eb184eb9d7))

## [0.6.1](https://github.com/vicanso/cyberapi/compare/v0.5.0..v0.6.1) - 2026-11-08

### ⛰️  Features

- *(bridge)* Enable zstd and gzip response compression with zstd preferred - ([1306f3f](https://github.com/vicanso/cyberapi/commit/1306f3f4209ab86c4326ecdfa22e497a144659a4))
- *(directory)* Support marking accounts as demo to disallow password changes - ([1f28db0](https://github.com/vicanso/cyberapi/commit/1f28db0ea594349c3fb5088a24e6db3d91cc7119))
- *(template)* Resolve bare {{variable}} placeholders and Postman dynamic variables - ([d90644d](https://github.com/vicanso/cyberapi/commit/d90644d00f896676df43ab83c508ee08da3b4bfc))
- *(update)* Stream download progress, parse release API assets, and auto-relaunch on install - ([247bd27](https://github.com/vicanso/cyberapi/commit/247bd270e64ea9424ca818d7e019e74a5f4e82e9))
- Show and toggle parameter required status and recheck web session on focus - ([a9f17c3](https://github.com/vicanso/cyberapi/commit/a9f17c3dc304aba5b99406f00e5df2e31b428b63))
- Set public preview from the home Edit project dialog - ([3ba0d9b](https://github.com/vicanso/cyberapi/commit/3ba0d9b999a9d4e464e755717ca801fc334d8428))
- Let a project publish its online documentation - ([0fe7f94](https://github.com/vicanso/cyberapi/commit/0fe7f943532288355dbd7ebc595903bc849f8c96))
- Toggle line comments in request editors and strip commented JSON trailing commas - ([0a97cd8](https://github.com/vicanso/cyberapi/commit/0a97cd82fafecb1af68d060d84b5859e45b184ca))
- Refine workspace tabs, parameter rows, menus, and card source badges - ([0b4d46e](https://github.com/vicanso/cyberapi/commit/0b4d46e266ab3c8641bd78ac0dd7d6c57ff28135))
- Make the online docs page searchable and stop recursive schemas - ([556b06a](https://github.com/vicanso/cyberapi/commit/556b06aa339e0cdcc9dc7cd2620c68c83d1bba44))
- Open a project from its outline and sync the edits - ([1d247ef](https://github.com/vicanso/cyberapi/commit/1d247efc9746bd14ddbe3199b864da965f6415be))

### 🐛 Bug Fixes

- *(web)* Keep wasm name section for wasm-bindgen in web-release and version asset URLs - ([3bea632](https://github.com/vicanso/cyberapi/commit/3bea6325a2dd88db4b4bdf8dafb65baa4039c5d6))

### 📚 Documentation

- Add live web demo link and credentials to README - ([628df45](https://github.com/vicanso/cyberapi/commit/628df457de7fb931e9d6a0093756b249650027a2))
- Record follow-up optimization plan in issue-plan.md - ([523e1e8](https://github.com/vicanso/cyberapi/commit/523e1e8667f4fd616ede98cc5c18178f2ecc4b7b))
- Update document - ([4185d88](https://github.com/vicanso/cyberapi/commit/4185d88b38ff9067c00d0a784555ef4faf13dc99))

### ⚙️ Miscellaneous Tasks

- *(package)* Install binaryen version_132 from GitHub releases for web build - ([5c54030](https://github.com/vicanso/cyberapi/commit/5c54030f379e1712aa618087c1aeace5a2e14f5b))

## [0.6.0](https://github.com/vicanso/cyberapi/compare/v0.5.0..v0.6.0) - 2026-11-08

### ⛰️  Features

- *(bridge)* Enable zstd and gzip response compression with zstd preferred - ([1306f3f](https://github.com/vicanso/cyberapi/commit/1306f3f4209ab86c4326ecdfa22e497a144659a4))
- *(directory)* Support marking accounts as demo to disallow password changes - ([1f28db0](https://github.com/vicanso/cyberapi/commit/1f28db0ea594349c3fb5088a24e6db3d91cc7119))
- *(template)* Resolve bare {{variable}} placeholders and Postman dynamic variables - ([d90644d](https://github.com/vicanso/cyberapi/commit/d90644d00f896676df43ab83c508ee08da3b4bfc))
- Show and toggle parameter required status and recheck web session on focus - ([a9f17c3](https://github.com/vicanso/cyberapi/commit/a9f17c3dc304aba5b99406f00e5df2e31b428b63))
- Set public preview from the home Edit project dialog - ([3ba0d9b](https://github.com/vicanso/cyberapi/commit/3ba0d9b999a9d4e464e755717ca801fc334d8428))
- Let a project publish its online documentation - ([0fe7f94](https://github.com/vicanso/cyberapi/commit/0fe7f943532288355dbd7ebc595903bc849f8c96))
- Toggle line comments in request editors and strip commented JSON trailing commas - ([0a97cd8](https://github.com/vicanso/cyberapi/commit/0a97cd82fafecb1af68d060d84b5859e45b184ca))
- Refine workspace tabs, parameter rows, menus, and card source badges - ([0b4d46e](https://github.com/vicanso/cyberapi/commit/0b4d46e266ab3c8641bd78ac0dd7d6c57ff28135))
- Make the online docs page searchable and stop recursive schemas - ([556b06a](https://github.com/vicanso/cyberapi/commit/556b06aa339e0cdcc9dc7cd2620c68c83d1bba44))
- Open a project from its outline and sync the edits - ([1d247ef](https://github.com/vicanso/cyberapi/commit/1d247efc9746bd14ddbe3199b864da965f6415be))

### 🐛 Bug Fixes

- *(web)* Keep wasm name section for wasm-bindgen in web-release and version asset URLs - ([3bea632](https://github.com/vicanso/cyberapi/commit/3bea6325a2dd88db4b4bdf8dafb65baa4039c5d6))

### 📚 Documentation

- Add live web demo link and credentials to README - ([628df45](https://github.com/vicanso/cyberapi/commit/628df457de7fb931e9d6a0093756b249650027a2))
- Record follow-up optimization plan in issue-plan.md - ([523e1e8](https://github.com/vicanso/cyberapi/commit/523e1e8667f4fd616ede98cc5c18178f2ecc4b7b))
- Update document - ([4185d88](https://github.com/vicanso/cyberapi/commit/4185d88b38ff9067c00d0a784555ef4faf13dc99))

### ⚙️ Miscellaneous Tasks

- *(package)* Install binaryen version_132 from GitHub releases for web build - ([5c54030](https://github.com/vicanso/cyberapi/commit/5c54030f379e1712aa618087c1aeace5a2e14f5b))

## [0.5.0](https://github.com/vicanso/cyberapi/compare/v0.4.0..v0.5.0) - 2026-11-01

### ⛰️  Features

- *(A6)* Check that a response conforms to a JSON Schema - ([494b9c1](https://github.com/vicanso/cyberapi/commit/494b9c1d706426e615a37668b5996663e4554323))
- *(A7)* Load test an API on the desktop - ([1855b16](https://github.com/vicanso/cyberapi/commit/1855b16afbb98e0ce9d72b822c51834da1073b20))
- *(B10)* Opt-in local polling of bound sources to match API field docs - ([35c7783](https://github.com/vicanso/cyberapi/commit/35c7783e08f401722fd08509e08bdd9d9569ec5b))
- *(B7)* A project keeps the address it was imported from, and syncs from it again - ([9e9b112](https://github.com/vicanso/cyberapi/commit/9e9b112dfd7a5fb546d97c4e6da896e2d4886407))
- *(B8)* Import a .http file, and its environment files - ([6def49d](https://github.com/vicanso/cyberapi/commit/6def49d7192ca3c9b74a2b353621525c498acbe8))
- *(B9)* Bind an import source to a folder and sync it there - ([856603a](https://github.com/vicanso/cyberapi/commit/856603a952a5b003f9dae9dd8448f8d00bde71e6))
- *(D5)* Folders and APIs have variables of their own - ([4fcc5ab](https://github.com/vicanso/cyberapi/commit/4fcc5ab8887b72e7fd8f22bc589c263e1e72c81f))
- *(D6)* An environment marked as production asks before a send that may change something - ([8c27841](https://github.com/vicanso/cyberapi/commit/8c27841ec4bc4a7e272e2d321986690e54dbffdd))
- *(D7)* More template functions, and now() shifted - ([fc7c3ab](https://github.com/vicanso/cyberapi/commit/fc7c3abdd1eb74894da5df12815fc6da2f173e77))
- *(F1)* Align the tab bar and tree header at 36px and disambiguate same-name tabs - ([b8fc268](https://github.com/vicanso/cyberapi/commit/b8fc268080c190ac0741848ab652368b2622fb6d))
- *(F10)* Per-parameter descriptions in query, headers and form bodies - ([5857741](https://github.com/vicanso/cyberapi/commit/5857741a6f4a5573b471abd231542464d8c28afc))
- *(F11)* Show and edit request and response field schemas in Docs - ([0f3b9aa](https://github.com/vicanso/cyberapi/commit/0f3b9aa16e9592633642327b74e12fff40513632))
- *(F5)* Copy or move an API or a folder to another project - ([755eb2c](https://github.com/vicanso/cyberapi/commit/755eb2ca578475d03d2e8d6de34ec1e648a424fd))
- *(F6)* Undo a delete from the tree, and the desktop backs up every day - ([714f098](https://github.com/vicanso/cyberapi/commit/714f098be7a67892fac38beece8fe722d44f4632))
- *(F7)* Open a tab in a window of its own on the desktop - ([cbf8a58](https://github.com/vicanso/cyberapi/commit/cbf8a58c417d73421620fb00ebb56ae1e5c523e1))
- *(F8)* Find an API by its path in the command palette - ([fbc81ae](https://github.com/vicanso/cyberapi/commit/fbc81ae921975e6782afcb91adc4fab3ad993060))
- *(F9)* Pick a file on any multipart row, and import binary fields as file:// - ([dc409b8](https://github.com/vicanso/cyberapi/commit/dc409b887589c520d60a401d96342a832d059e99))
- *(G8)* Compare a project's version with now, or with the version after it - ([7220ffe](https://github.com/vicanso/cyberapi/commit/7220ffe9856b8fb613d46ed25bfcc9879ce79491))
- *(source)* Follow the document on sync except values and secrets - ([55bf382](https://github.com/vicanso/cyberapi/commit/55bf382a05209f08ff035471ccb36ac4266c236e))
- *(source)* Add periodic auto-sync with configurable interval for bound OpenAPI sources - ([bbaa963](https://github.com/vicanso/cyberapi/commit/bbaa9636b89e2bbe0199dad84a5a3ba8df805f49))
- *(source)* Highlight breaking schema changes in source sync preview - ([69fea4a](https://github.com/vicanso/cyberapi/commit/69fea4a9714ab67a7b59ea72dabc39e4be5e80e3))
- *(workspace)* Keep pinned APIs out of the open tabs bar - ([2d6646e](https://github.com/vicanso/cyberapi/commit/2d6646ee475679f2a6eb303908153b449caecaa2))
- Show path, query, and header types from OpenAPI - ([5dda0f0](https://github.com/vicanso/cyberapi/commit/5dda0f0cedcc7cbea25974f3e95d52d7bded160f))
- Add OIDC sign-in, snapshot assertions, and page file picks - ([b687e54](https://github.com/vicanso/cyberapi/commit/b687e5468eba615b5fe7f92a3ac6effdbf8dcd2b))
- Support per-send dynamic templates in load tests and per-window environments - ([7001694](https://github.com/vicanso/cyberapi/commit/700169411c405ff981b674115267b9a04af13f9f))
- Add local loopback MCP server to the desktop app - ([42fe4ad](https://github.com/vicanso/cyberapi/commit/42fe4ad578456cfd3e2c97bcdfc8e4117ca0cd9f))
- Serve read-only HTML project documentation on cyberapi-bridge - ([5b8d0f9](https://github.com/vicanso/cyberapi/commit/5b8d0f9e1870c2523e561cc5675607912c736e04))
- Add shared project mock endpoint on cyberapi-bridge - ([d90cbc6](https://github.com/vicanso/cyberapi/commit/d90cbc689d9534c2800494bdfa7821d477a712c1))
- Add multi-environment matrix view and duplicate variable cleanup - ([be940dc](https://github.com/vicanso/cyberapi/commit/be940dca0fcfcc92e75b3b39f68f2157995b8ebc))
- Support visual editing and substitution of URL path parameters - ([b694be3](https://github.com/vicanso/cyberapi/commit/b694be3b72fcc4cbe27a7daff970a5b2d8b170f1))
- Add quick copy and filtering for response headers and details - ([5e73225](https://github.com/vicanso/cyberapi/commit/5e732259e331b4039dca1a6d55a74c58910b03f5))
- Allow copying g() references and adding assertions or extractions from response JSON tree - ([509a124](https://github.com/vicanso/cyberapi/commit/509a124407e13bc06e2ca8d959ac450ef1c1aec9))
- Add sample JSON body generation from request schema - ([53cb845](https://github.com/vicanso/cyberapi/commit/53cb845c9a33bfe11bf16ad162c170e5dfdaf6e6))

### 🐛 Bug Fixes

- *(BUG-1)* Now() with a shift past the calendar is an error, not a panic - ([bc73e64](https://github.com/vicanso/cyberapi/commit/bc73e64bbd46992d1968919ec23cc8d473388ee3))
- *(BUG-10)* An undo beaten by a save is tried again, and kept when it fails - ([99490bb](https://github.com/vicanso/cyberapi/commit/99490bb89f589b620bf7268d8289c9179eb22fdc))
- *(BUG-11)* An imported schema assertion the reader changed is theirs - ([d575297](https://github.com/vicanso/cyberapi/commit/d5752973b564d9131c65bc04902b5425eb225f43))
- *(BUG-12)* An OpenAPI 3.0 schema reads as JSON Schema with nullable refs and any property name - ([5b7c874](https://github.com/vicanso/cyberapi/commit/5b7c874d27c1adf0e26dcbe98cc6ede68d736918))
- *(BUG-13)* Syncing from a source merges what its address holds, not the last one's - ([c073a30](https://github.com/vicanso/cyberapi/commit/c073a3099caa6a9d922c0d8c9174e2a4ffdf5afa))
- *(BUG-14)* An import remembers the address only for the text fetched from it - ([37193c6](https://github.com/vicanso/cyberapi/commit/37193c66df29724e0b8a39137140f98be9e9a83d))
- *(BUG-16)* A .http request with a pre-request script is imported - ([1b3c39d](https://github.com/vicanso/cyberapi/commit/1b3c39d52cf45b3276b5d3c6f57ac5edc37c0d8c))
- *(BUG-17)* A tab's own window keeps the keys after a dialog closes - ([010473d](https://github.com/vicanso/cyberapi/commit/010473d9d860f2808ebba248a82c3bf9ad5b19e2))
- *(BUG-18)* A tab's own window opens on the main window's display - ([a27ec7b](https://github.com/vicanso/cyberapi/commit/a27ec7b333697c64ac36da477158ad5693cc396a))
- *(BUG-19)* A project settings change made before the last is written keeps it - ([a95c7fe](https://github.com/vicanso/cyberapi/commit/a95c7fe57260a62ecc5e1aa800a4c1b8e7fcf706))
- *(BUG-2)* A production send that asks for prompts can go - ([5cca505](https://github.com/vicanso/cyberapi/commit/5cca505d37f7bbbe0524a684e060ce4e11dd2c9f))
- *(BUG-20)* A version comparison shows a request's changes a line at a time - ([1db5fcf](https://github.com/vicanso/cyberapi/commit/1db5fcf2c9f03b3d67d7770214c4b2fb58a90e3d))
- *(BUG-21)* A version comparison keeps its version by id - ([b72f1c2](https://github.com/vicanso/cyberapi/commit/b72f1c2d0378ee00643a7ed60d4f62ea987ef3f5))
- *(BUG-22)* An OpenAPI 3.0 export writes its schemas as 3.0 has them - ([1349376](https://github.com/vicanso/cyberapi/commit/1349376e0c8fa2366bf3236ca200ba0b4977bdaf))
- *(BUG-23)* Copying into a server copy keeps the base it was synced to - ([de75440](https://github.com/vicanso/cyberapi/commit/de7544071e32c7ac9bbaa9dc6599ba23e48c5524))
- *(BUG-24)* An undo notice goes with its project - ([7dac401](https://github.com/vicanso/cyberapi/commit/7dac401a05e34197ebd9929086f9bf8f803ba9b1))
- *(BUG-25)* A multipart part that starts with < is text unless it names a file - ([0f74ed0](https://github.com/vicanso/cyberapi/commit/0f74ed0518a8bd3006a755c976949d2a412b634e))
- *(BUG-26)* An import reads a file that starts with a byte-order mark - ([05d932e](https://github.com/vicanso/cyberapi/commit/05d932ebdd1795c3fa8ba53f017942a52beac7de))
- *(BUG-27)* Digests and urlEncode take the bytes they are given - ([01f5806](https://github.com/vicanso/cyberapi/commit/01f58068cd54aef5a76f506108cbfd230f205560))
- *(BUG-3)* An undone delete keeps the reader's own items their own - ([294da82](https://github.com/vicanso/cyberapi/commit/294da82d868ad23a6067f4606b08721553fe62c8))
- *(BUG-4)* An API's editor shows that API's tab, in any window - ([6cd91ba](https://github.com/vicanso/cyberapi/commit/6cd91ba6436f4077782dc1f94ee319b0128afd63))
- *(BUG-5)* Closing a tab's window does not write back a request replaced meanwhile - ([67d4a4d](https://github.com/vicanso/cyberapi/commit/67d4a4de595e3142054c64ea96bb8d60e6fa7781))
- *(BUG-6)* A backup named ahead of the clock does not make one due every hour - ([721c11d](https://github.com/vicanso/cyberapi/commit/721c11d79218de7ce951f0965b4c57c1ba532824))
- *(BUG-7)* A load test takes as long as its sends - ([10043ba](https://github.com/vicanso/cyberapi/commit/10043ba36f61242e7aac90492bf4640b2452709a))
- *(BUG-8)* A load test counts a failed gRPC call as a failure - ([b3d15ac](https://github.com/vicanso/cyberapi/commit/b3d15acab313b63e301daf429ef5cdfa2cae286c))
- *(BUG-9)* Each delete has a number of its own, and only the last one's notice stays - ([38c3ac9](https://github.com/vicanso/cyberapi/commit/38c3ac985ccedcf32c5de638c12e12f8bc49186b))
- *(Q-1)* Sync from source fetches when asked, and points out a local address - ([398d8dd](https://github.com/vicanso/cyberapi/commit/398d8dd1927f39c5b63c8a0685d0bd946b6f6c98))
- *(Q-2)* What a source no longer has is looked for in its own folder - ([bab2b2c](https://github.com/vicanso/cyberapi/commit/bab2b2cbd20b6ded0448c66025adf69cf70bafcd))
- *(Q-3)* Importing a project's source again keeps the folder it went into - ([e102291](https://github.com/vicanso/cyberapi/commit/e1022918a4f11f9d3213d260d1d3b964ce0f97a2))
- *(Q-4)* Folder and API variables offer no template hints - ([156ef82](https://github.com/vicanso/cyberapi/commit/156ef82eb7fd14cc247c3ee8be85f3b9e23bd6c2))
- *(import)* Keep the reader's values when updating APIs from an import or source sync - ([0f018e6](https://github.com/vicanso/cyberapi/commit/0f018e6417bfed28de8015240a427056504a4db1))
- *(import)* Compare and display resolved host URLs when matching existing APIs ([#84](https://github.com/vicanso/cyberapi/issues/84)) - ([6b705df](https://github.com/vicanso/cyberapi/commit/6b705df563dbde8b7363a2fbed112fab70955227))
- Select an opened pin, and correct the import and source text - ([988d99e](https://github.com/vicanso/cyberapi/commit/988d99eece6f55bf282c48557d5edddc69d29f6d))
- Address issues #78-#89 across import, assertions, auth, send, and i18n - ([2060e6c](https://github.com/vicanso/cyberapi/commit/2060e6c02acd0e2260ceefa0c585aa2e14b900bc))
- Add response search bar and fix first-character overwrite on Ctrl+F ([#63](https://github.com/vicanso/cyberapi/issues/63)) - ([b967374](https://github.com/vicanso/cyberapi/commit/b96737462b4ea3fce1af70bef63a0da2fa67a2a7))
- An open pin yields on the first click to another API - ([293e96d](https://github.com/vicanso/cyberapi/commit/293e96d2865eb654b95e7f501652e54321cc7fb7))

### 📚 Documentation

- Show the desktop app on the front page - ([217ea1a](https://github.com/vicanso/cyberapi/commit/217ea1a87e6ed5452f6fae1fda96edabfa88f3e6))
- Keep the front page short and split the long feature guides out - ([7cf2715](https://github.com/vicanso/cyberapi/commit/7cf27152915aaaf2637be48c0dbcf959f3fc697b))
- Record next-round feature candidates and #84 follow-up in issue-plan - ([485ea16](https://github.com/vicanso/cyberapi/commit/485ea161aef1328ab8e43ac20a47c181d4a27718))
- Record candidate feature optimizations and roadmap in issue-plan - ([09705fb](https://github.com/vicanso/cyberapi/commit/09705fb2cc0d6a387c614a92a07a796105afaafa))
- Convert CLAUDE.md to AGENTS.md and symlink CLAUDE.md - ([c20771b](https://github.com/vicanso/cyberapi/commit/c20771b71b5031eadcbdaab327453c6211c23100))
- The maintainer's calls on the review's open questions - ([7f3beec](https://github.com/vicanso/cyberapi/commit/7f3beec17e54f28c47ddda4bb766c71d5dc60d6c))
- What a review of the work since 0.4.0 found, and where the app is slow - ([3358d74](https://github.com/vicanso/cyberapi/commit/3358d7461cacca04ae273b453f7a6899d12dc94b))
- What is worth adding after 0.4.0, each with the way it goes unless changed - ([a80a88d](https://github.com/vicanso/cyberapi/commit/a80a88da08cb47dbd7d51f2f3ef28995a19036a9))

### ⚡ Performance

- *(PERF-1)* The tree's rows are made once and drawn only in view - ([08256f3](https://github.com/vicanso/cyberapi/commit/08256f35b89cd045770001645bacf5b1e6479426))
- *(PERF-10)* The request editor reads the request where it is - ([eb3424a](https://github.com/vicanso/cyberapi/commit/eb3424a7ba66af726244a06b5e861bc007fe0e91))
- *(PERF-11)* The command palette reads other projects only for a search - ([b30c40c](https://github.com/vicanso/cyberapi/commit/b30c40cbcd1a31dfa176da015d64b3170a5dad76))
- *(PERF-13)* A page writes a project's draft once the changes pause - ([579009b](https://github.com/vicanso/cyberapi/commit/579009b585168b83842beb9b4e62dbba9fe146f4))
- *(PERF-14)* PostgreSQL finds what a deleted API takes with it by an index - ([9155934](https://github.com/vicanso/cyberapi/commit/91559343cd1003590b07b530069b5a9758040c8f))
- *(PERF-15)* The bridge sends so many requests of all accounts at once - ([f48c1e8](https://github.com/vicanso/cyberapi/commit/f48c1e825864ad11fde32b0fafd957f3abb98baa))
- *(PERF-16)* A version comparison works out an API's changes in the background - ([193a92e](https://github.com/vicanso/cyberapi/commit/193a92e02c443b8ea0b67e2eb24455742311fb55))
- *(PERF-2)* A GraphQL answer's errors are read once per response - ([3adb321](https://github.com/vicanso/cyberapi/commit/3adb32191f8676792bd217a82f79bb8bad17d28f))
- *(PERF-3)* A large response shows its start without being read whole - ([6e05762](https://github.com/vicanso/cyberapi/commit/6e05762e92f2f9ccdbb6862c39907e28debf77bd))
- *(PERF-4)* The home page counts only the APIs of projects the reader reaches - ([99ff9cd](https://github.com/vicanso/cyberapi/commit/99ff9cd69a63cf1079da5db44dd8f7919758d744))
- *(PERF-5)* The run dialog draws only the results in view - ([422825e](https://github.com/vicanso/cyberapi/commit/422825eae08b8020524555a831ebe8fbb148b4d8))
- *(PERF-6)* An open stream redraws once a second and keeps at most 64 MB - ([81c93e9](https://github.com/vicanso/cyberapi/commit/81c93e9915af9488bd3e8eae81f3cf6d97b59771))
- *(PERF-7)* A sync on the bridge writes what changed - ([d18dd54](https://github.com/vicanso/cyberapi/commit/d18dd54a98699a31928ac203d60ce03b07f5ca68))
- *(PERF-8)* An API holds only its newest answer whole - ([0e20071](https://github.com/vicanso/cyberapi/commit/0e20071aea6e1ce6ede2d987fbcd19ba1f38acdc))
- *(PERF-9)* An opened API reads its history without the bodies - ([c934753](https://github.com/vicanso/cyberapi/commit/c934753b87f35f08d72c6008e36e7e8d85019f2d))
- Parse large JSON response trees and assertion bodies in background - ([b0c46fa](https://github.com/vicanso/cyberapi/commit/b0c46fa2c940531235ecad5d88318dfef4bc5911))

### 🧪 Testing

- *(store-sql)* Use global tracing subscriber in round_trips to avoid callsite interest race - ([0b795af](https://github.com/vicanso/cyberapi/commit/0b795af23d37113404788db8ed8f98963a96eb55))

### ⚙️ Miscellaneous Tasks

- *(web)* Pin nightly toolchain in cyberapi-web to avoid rustc E0391 regression - ([41acc42](https://github.com/vicanso/cyberapi/commit/41acc426f90734f196e6fa8e7f7ce145aff9b96d))
- *(web)* Pass --enable-simd to wasm-opt for stripped release wasm - ([dbd4d51](https://github.com/vicanso/cyberapi/commit/dbd4d5187881910a12e8a9c796c44c2fbbb8660f))
- Package cyberapi-cli archives in desktop release builds - ([1e6fb23](https://github.com/vicanso/cyberapi/commit/1e6fb236dd98608ae5c9c2fe95d0ab0066e903cd))
- GPUI Kit 0.8.1, and secondary shortcuts still load from the host - ([3322be0](https://github.com/vicanso/cyberapi/commit/3322be0ecfd3b29ea6872d4cb9b4637b8462afad))

## [0.4.0](https://github.com/vicanso/cyberapi/compare/v0.3.0..v0.4.0) - 2026-10-28

### ⛰️  Features

- *(A1)* MCP's get_api lists an API's assertions; the docs say what assertions do - ([52ebeb9](https://github.com/vicanso/cyberapi/commit/52ebeb9b4d1a03260c52ce6f9f91836707b0b6ad))
- *(A1)* An Assert tab edits an API's assertions, each marked against the response shown; the status line counts how many held. The Raw HTTP tab is Wire (报文), to fit - ([e62e454](https://github.com/vicanso/cyberapi/commit/e62e454c28229be69ec5c12b41f2da8e9237cad4))
- *(A1)* An API's assertions on its status, headers, JSON, body, time and size, kept in its request; model 6 - ([a93243f](https://github.com/vicanso/cyberapi/commit/a93243fa2210658dbc468e3e5fcc7c5489cbeaa5))
- *(A3, A2)* Run a folder or the project, once or for each row of a data file, values taken from one answer for the requests after it - ([4c94709](https://github.com/vicanso/cyberapi/commit/4c94709ce46e80094577494f5ed5d8b82374ddcc))
- *(A4)* Cyberapi-cli run — a project file's APIs run from a terminal or CI, as Run… runs them - ([8bf2cd7](https://github.com/vicanso/cyberapi/commit/8bf2cd774219ad1148978193075a37d976eb7804))
- *(B1, B2)* A project or a folder exports as a Postman collection (v2.1) or an OpenAPI 3.0 document (YAML) too, from the export submenu - ([3c08f44](https://github.com/vicanso/cyberapi/commit/3c08f44e36d5ca8b15e59593edd38059c6c0fd90))
- *(B3)* Importing again into a project adds only what is new, into the folders of the same name, or also updates the APIs it has - ([829eec1](https://github.com/vicanso/cyberapi/commit/829eec1cf3438cf835545602f64349523e8efa10))
- *(B3)* An address in the import dialog is fetched, as the app sends, redirects followed and nothing kept - ([5edd405](https://github.com/vicanso/cyberapi/commit/5edd4050151c2566be3dea93c379455f80b81d8e))
- *(B4)* Imports bring how they sign in and their environments — Postman's and Insomnia's auth at every level, OpenAPI's security schemes as the project's, a Postman environment file and Insomnia's sub-environments as named environments; the project keeps its own auth, and an environment it has gets only what it lacks - ([35a8460](https://github.com/vicanso/cyberapi/commit/35a8460efbca36ecf59e9996f0d0d464ea22fe1a))
- *(B5)* Imports HAR archives, Hoppscotch collections and environments, Bruno .bru files and OpenCollection documents - ([130b64f](https://github.com/vicanso/cyberapi/commit/130b64fc84733cdcb1beeb7d9a4fdbb4bf29511d))
- *(B6)* Copy a request as Node.js axios, PHP Guzzle, Rust reqwest, Java's and C#'s HttpClient or Swift's URLSession - ([05f4eac](https://github.com/vicanso/cyberapi/commit/05f4eac8e7cfc8344ed239bbd870579e02adedfd))
- *(C2)* Digest auth — a 401 that asks for Digest (MD5 or SHA-256, -sess, qop=auth) is answered once by sending again signed; an API, folder or project can sign in with it; cURL copies it as --digest; data model 7 - ([9353619](https://github.com/vicanso/cyberapi/commit/9353619a1de580ea4d3bcaaa4fff8e39e2f34ca0))
- *(C4)* OAuth tokens kept as cookies are, and an audience and a resource asked with - ([06932bb](https://github.com/vicanso/cyberapi/commit/06932bb34243dabd328ab513c505432ee12cf043))
- *(C4)* OAuth 2.0's client credentials and password grants, the token asked for before sending and kept in memory - ([ba038e3](https://github.com/vicanso/cyberapi/commit/ba038e3c1fa5608922bb42232564f1af4eef972c))
- *(C5)* Client certificates by host (PEM, or PKCS#12 with its password) and authorities trusted besides the system's, in the desktop's settings; only the desktop's engine reads the files, never the bridge's; cURL copies them - ([992d261](https://github.com/vicanso/cyberapi/commit/992d261bc54d0b5dcbfaa7f490dae800af0647e1))
- *(D1)* {{prompt(label, start)}} asks for a value as the request is sent: one dialog for all of them, what was typed kept by project until the app quits; an AI assistant's send that has one is refused - ([b98b1c3](https://github.com/vicanso/cyberapi/commit/b98b1c3189d9d5e8afa1cbfd83c491b92f38b25e))
- *(D2)* {{env(NAME)}} reads this machine's environment variable — the app's own, else what the login shell exports, so an app opened from the Dock finds what ~/.zshrc sets; one not set stops the send; a page and the bridge read none - ([bdd93eb](https://github.com/vicanso/cyberapi/commit/bdd93eb4d078b9a4cbc57cb849a579d564914b8f))
- *(D3)* Secret variables, their values each reader's own and never in the project - ([3504c5c](https://github.com/vicanso/cyberapi/commit/3504c5c2f620cf5c49c476a8fba222e4f92bd15e))
- *(D4)* The history keeps as many as the settings say, a project lists its recent responses, and two responses compare - ([e909c4c](https://github.com/vicanso/cyberapi/commit/e909c4c6c5ef44b41b071dbd9c4af50b59ac14de))
- *(E1)* WebSocket APIs, connected on the desktop with what went each way kept - ([015cb53](https://github.com/vicanso/cyberapi/commit/015cb53d81ea8cd80aa1653fafae361423764871))
- *(F1)* Each API opened stays open as a tab, its editor, answers and request on its way kept - ([e6b5e65](https://github.com/vicanso/cyberapi/commit/e6b5e651e5b2e124416d191a069cfba80d40e333))
- *(F2)* A command palette on ⌘/Ctrl-K — an API in any project, a project, an environment or a command - ([f88ff54](https://github.com/vicanso/cyberapi/commit/f88ff542d1ea666d16fbac5ddf3775dcaada7dca))
- *(F3)* What APIs and folders are for, and answers kept as examples, with the project - ([43ba5cf](https://github.com/vicanso/cyberapi/commit/43ba5cf3d0e10490be4d4167dececdce539520f9))
- *(F4, #51)* A Raw HTTP tab shows the whole exchange as curl -v prints it, sent secrets masked till shown - ([d77b7e4](https://github.com/vicanso/cyberapi/commit/d77b7e45ca9e062caa211e137bc082da1e8405b2))
- *(G1)* A project of the desktop's own is uploaded to its server under the same id, and becomes its copy in place, its history kept - ([6a80d85](https://github.com/vicanso/cyberapi/commit/6a80d8524c59d3e23a0ea5ee45c617b94c1da872))
- *(G1)* A project may be made with the id it is given, unless one has it - ([470de4a](https://github.com/vicanso/cyberapi/commit/470de4ac208ff6874f53a1c3a695a0f46b61fb93))
- *(G2)* A project's mock server on the desktop, answering from its examples - ([4993a0f](https://github.com/vicanso/cyberapi/commit/4993a0f63648110f2cfd80f053cff8a4a9459c3e))
- *(G4)* The server keeps a project's last 50 versions, and an editor puts one back - ([b0b51cb](https://github.com/vicanso/cyberapi/commit/b0b51cbe3d9cbfae14808b2013416498d0845ae9))
- *(G6)* A Helm chart for the web version - ([be58427](https://github.com/vicanso/cyberapi/commit/be5842733d4cb66625cab550e56d809f180f24a6))
- *(H1)* An MCP send reports each assertion, and the history keeps none - ([9505d7a](https://github.com/vicanso/cyberapi/commit/9505d7ad0312b19f6bf300afa2e33e4004aee0bc))
- *(H1)* An MCP token allowed to change makes and changes APIs where its account edits - ([054e92a](https://github.com/vicanso/cyberapi/commit/054e92a5f9ed41c0b448bcaba49befe546bcc06a))
- *(sync)* A server project's card has a cloud, crossed out while the server is out of reach; a list the server cannot give keeps the last - ([45c1c90](https://github.com/vicanso/cyberapi/commit/45c1c905b3f6d81f523b4ac51175a382d4f1df4f))
- The API tree opens at 240 px - ([5d44019](https://github.com/vicanso/cyberapi/commit/5d44019b5a037a42ec85c1be842c204eb7834b89))
- The open-API bar hides from Editor, and pins stay - ([88ea6e3](https://github.com/vicanso/cyberapi/commit/88ea6e3d16fe34aa313c4b7ddcba9939668e8d0b))
- A text body shows 1 or 2 MiB, chosen in Data - ([668bb07](https://github.com/vicanso/cyberapi/commit/668bb0772f05a81daf94f521e0585e6a4aa574be))

### 🐛 Bug Fixes

- *(F4, #43)* The last response fades while the next request is on its way - ([e2e8f4c](https://github.com/vicanso/cyberapi/commit/e2e8f4c966bcf14e0c8a3885e83cb4b308a23342))
- *(F4, #43)* Each list's bulk editor shows a line of its own kind, page: 1 for the query - ([79b1a76](https://github.com/vicanso/cyberapi/commit/79b1a764479d068aeb6954ac5bea569da002f827))
- *(F4, #44)* The Window menu's Zoom and Minimize act after the dispatch, when the window can be updated - ([6c20e88](https://github.com/vicanso/cyberapi/commit/6c20e88fc1799b9729b10da8b891a6803cea8aeb))
- *(sync)* A server project's cloud is blue, amber while its server is out of reach - ([0ccbc2d](https://github.com/vicanso/cyberapi/commit/0ccbc2d6c8427d8c3b67c0c830de1abab87b24cf))
- *(sync)* The projects page asks the server for its list again while it shows, when the window comes back and on a click, so a team's new project comes in - ([126b92b](https://github.com/vicanso/cyberapi/commit/126b92b65c775075a198fbd9a986aa2b61c8dafa))
- The server sends requests to public addresses only - ([9c33757](https://github.com/vicanso/cyberapi/commit/9c33757414b297e0c3023afe26d0fdd4da91c1c2))
- Another pinned API can still be chosen by its shortcut - ([643f71d](https://github.com/vicanso/cyberapi/commit/643f71d97071527da1a62b2db95807249af5ae9d))
- The browser drops an input method's first key instead of inserting it - ([77322aa](https://github.com/vicanso/cyberapi/commit/77322aa4f19dbd5217517f3e9e42d948500096b6))
- The Tauri app's first environments table gives way to the named environments, and the desktop logs to a file - ([df6ba18](https://github.com/vicanso/cyberapi/commit/df6ba18bcb76f2f2cd9d07cd091507c63ce282b3))
- Fix accesskit - ([2403289](https://github.com/vicanso/cyberapi/commit/24032899200b5806fa3489fc932b94f88de1bf97))

### 📚 Documentation

- What the rest of the plan does where it had questions, and the order it goes in - ([5460c89](https://github.com/vicanso/cyberapi/commit/5460c890575b6aefec89a4312db21b41f3bc221a))
- #74–#77 are done, and the Touch Bar crash's patch is in - ([a0dcf33](https://github.com/vicanso/cyberapi/commit/a0dcf330cd070a3d6ac1b240a0716c7aa3baa539))
- C1 waits; every vendor signs a little differently - ([f668d10](https://github.com/vicanso/cyberapi/commit/f668d102a7c9ab4cfb902ed716da7a5f229bf07c))
- B4 waits, with how it will go when it is done - ([ffb38cb](https://github.com/vicanso/cyberapi/commit/ffb38cb3657b8e35917f0ed08fd3795a8cb992ba))
- B3 is done - ([87910df](https://github.com/vicanso/cyberapi/commit/87910df04ac92116a5f0ab5ae6527ac4ecbeea75))
- F4 is done, the Linux part of #44 left to check there - ([b1d4a57](https://github.com/vicanso/cyberapi/commit/b1d4a57083c42451ea9096b0d066d0d2f4b29d04))
- What is worth building after 0.3.0, from competitors, user demand and our own leftovers - ([81ead12](https://github.com/vicanso/cyberapi/commit/81ead12809e9981f37bec87c06f571e2eebd5467))
- One line on installing in the README, the details in docs/INSTALL.md - ([13ef737](https://github.com/vicanso/cyberapi/commit/13ef73767f33312b739466d7cdc24fb8c2b45676))

### ⚡ Performance

- *(import)* A big text is held beside the editor, which shows its start unwrapped, and is described in the background - ([63fd418](https://github.com/vicanso/cyberapi/commit/63fd41867b33d8abf8652765a4126936a8faa88b))

### ⚙️ Miscellaneous Tasks

- *(macos)* CYBERAPI_NO_ACCESSIBILITY starts the desktop app without AccessKit, to tell whether it is what clashes with the Touch Bar when a window closes - ([272d8c1](https://github.com/vicanso/cyberapi/commit/272d8c12ed9ae07ead6c681f72f2b5766d657b38))

## [0.3.0](https://github.com/vicanso/cyberapi/compare/v0.2.1..v0.3.0) - 2026-10-25

### ⛰️  Features

- *(account)* An MCP Tokens dialog — issue a token with a lifetime and leave to send, copy it and the Claude Code line once, revoke after asking - ([50df22c](https://github.com/vicanso/cyberapi/commit/50df22c0e6492217fa27bb05aeef915a583d5dac))
- *(auth)* A folder's settings dialog sets its auth and headers, a project auth dialog the project's, and an API that inherits says what it signs in with and where from (#66, batch 4 step 4, the dialogs) - ([cce2ba0](https://github.com/vicanso/cyberapi/commit/cce2ba0793a12f8aeb7444d6825298413357829b))
- *(auth)* Folders and projects set auth for their APIs, and folders' headers too, kept beside the tree in every store, synced, backed up and exported; an API that inherits signs in as the nearest folder that says, else the project (#66, batch 4 step 4, storage and sending) - ([420b28d](https://github.com/vicanso/cyberapi/commit/420b28dff18ba0f197bbe67bcbb8769910425aea))
- *(auth)* An API signs in with Basic, a bearer token or an API key in a header or the query, or inherits, its values templates and its secrets masked; the old Basic list is read as Basic and no longer written (#66, batch 4 step 3) - ([7235d85](https://github.com/vicanso/cyberapi/commit/7235d8555dca83cf6bfb5d8472e24322028227f2))
- *(bridge)* An MCP server at /v1/mcp — an account's token reads its projects, APIs, variables and history with secrets masked, and sends only when issued to - ([92588b3](https://github.com/vicanso/cyberapi/commit/92588b3fb5b3e4ce7bd5dcdf763ff8e08b53a091))
- *(bridge)* Requests reach private networks by default, never the bridge's own host or link-local, with --public-only for the strict policy, and a refusal names the address - ([e49bc32](https://github.com/vicanso/cyberapi/commit/e49bc32ae6a055c9193856c30c31bfd0a49db0e5))
- *(bridge)* --base-path mounts the page and the API under a prefix with the cookie kept to it, and a sign-in is kept 30 days unless unticked - ([aa394d4](https://github.com/vicanso/cyberapi/commit/aa394d46cff283e2987d3802454cd5242d1b7049))
- *(build)* A nightly is versioned as the next patch's pre-release with its day and commit, and every build reports its commit ([#54](https://github.com/vicanso/cyberapi/issues/54)) - ([397b989](https://github.com/vicanso/cyberapi/commit/397b98968c21c0033ef28ac0474b2630ce9f236f))
- *(code)* A request copies as HTTPie, JavaScript fetch, Python requests or Go net/http code as well as cURL, from the response's and the tree's menus ([#69](https://github.com/vicanso/cyberapi/issues/69)) - ([98a24a1](https://github.com/vicanso/cyberapi/commit/98a24a1701834f771a353ac28c7d42ca8792fe3f))
- *(core)* The rules of the update check: latest.json, which version is newer, this machine's package, its sum - ([5c4eb70](https://github.com/vicanso/cyberapi/commit/5c4eb70f72e5732832c4b0eb5567fb9958405787))
- *(editor)* The request column's width presets are one menu beside the tabs, saying the share it is at, so the five tabs fit a narrow column - ([59d9660](https://github.com/vicanso/cyberapi/commit/59d9660287a588334fa9d5f953b7485765483fa7))
- *(editor)* A GraphQL endpoint's schema, fetched by introspection, completes the query's fields, arguments and enum values - ([5b73f0b](https://github.com/vicanso/cyberapi/commit/5b73f0b62b3d95c64c9d2572f3708e470fff92b5))
- *(editor)* A GraphQL body — query, variables and operation, sent as JSON by a POST and as parameters by a GET, the query highlighted, a response's errors shown - ([7ed449c](https://github.com/vicanso/cyberapi/commit/7ed449cb48ca1d9b523724fad4869f3f9dbd3a66))
- *(editor)* A query typed or pasted into the URI moves to the Query list as the field is committed ([#50](https://github.com/vicanso/cyberapi/issues/50)) - ([137a858](https://github.com/vicanso/cyberapi/commit/137a858a722338d9575f65a58c56884aecf30b4e))
- *(environments)* Switch environments beside the project's name, and keep each one's variables in its own layer of the variables dialog, where environments are made, renamed and deleted; a {{NAME}} typed at the URL's start moves to its picker (#61, batch 4 step 6, the interface) - ([c330561](https://github.com/vicanso/cyberapi/commit/c3305610b49125415ee9f08db915407b92fd0155))
- *(environments)* A project's named environments, each with variables of its own over the shared ones, kept in every store, synced, backed up and read by MCP; a send in one takes its variables first (#61, batch 4 step 5, storage and rules) - ([c82de97](https://github.com/vicanso/cyberapi/commit/c82de9785dc76fdaadef2a6ae6363d05c4f292cf))
- *(graphql)* The schema chip opens the schema to browse — types, fields, arguments and what they are for — a field clicked going into the query ([#70](https://github.com/vicanso/cyberapi/issues/70)) - ([38e7c25](https://github.com/vicanso/cyberapi/commit/38e7c25c4b24768a73ab3d64532ac45490224ba2))
- *(graphql)* A response's errors are marked in the query where their locations point, while the query is the one sent ([#70](https://github.com/vicanso/cyberapi/issues/70)) - ([4c148ad](https://github.com/vicanso/cyberapi/commit/4c148ad2fa8ef00ed15bb63af0e903cf1b5a9c09))
- *(graphql)* Format indents the query too, a field a line, its comments kept, and leaves a query not complete as it is, saying why ([#70](https://github.com/vicanso/cyberapi/issues/70)) - ([7ba0e05](https://github.com/vicanso/cyberapi/commit/7ba0e053e725cae04f53b47abdcf4e899c657dad))
- *(graphql)* A subscription asks for an event stream, which it then shows as it comes - ([abefb38](https://github.com/vicanso/cyberapi/commit/abefb382e643cf3ac8dbb32903d6f564bfc485e1))
- *(grpc)* The address field asks for host:port, and a call's response has no Cookies tab and calls its headers metadata ([#73](https://github.com/vicanso/cyberapi/issues/73)) - ([b486805](https://github.com/vicanso/cyberapi/commit/b486805fb815550846c62cef17ae634788c82275))
- *(grpc)* Server-streaming calls — the replies show as they come, each with its time, until the stream ends or is stopped, and are kept a line each - ([77305d5](https://github.com/vicanso/cyberapi/commit/77305d530bcb68469d3c059759ec2ed14053fa7b))
- *(grpc)* Unary gRPC calls — methods from server reflection or .proto files, a JSON message encoded with the definitions the API keeps, the reply and its status read back - ([fd13488](https://github.com/vicanso/cyberapi/commit/fd134880347c3808ce50f48dbba6b81d0d5b6e5e))
- *(history)* Each entry shows the method and path it was sent to, and the menu says picking one puts its request back ([#68](https://github.com/vicanso/cyberapi/issues/68)) - ([46b885b](https://github.com/vicanso/cyberapi/commit/46b885b666d431004b7b63822d1aa09038167e24))
- *(http)* The desktop's requests go through an HTTP or SOCKS5 proxy, set in the settings or taken from the environment; the bridge goes straight to every server ([#60](https://github.com/vicanso/cyberapi/issues/60)) - ([03da11a](https://github.com/vicanso/cyberapi/commit/03da11a5641c5b866cccd70f188ca48254054cf2))
- *(http)* Zstd bodies are decoded and asked for, and a body encoded several times is decoded layer by layer - ([afc1328](https://github.com/vicanso/cyberapi/commit/afc1328827dc9fceffbb8be23792144c1b545577))
- *(http)* The trailers after a response body are kept, where a gRPC call's status is - ([7208032](https://github.com/vicanso/cyberapi/commit/720803262635b9abbb6b31ac92ae3d0759153f3f))
- *(import)* Swagger and OpenAPI documents written in YAML import as their JSON would, and a YAML one on the clipboard fills the dialog ([#59](https://github.com/vicanso/cyberapi/issues/59)) - ([9192d62](https://github.com/vicanso/cyberapi/commit/9192d62cbc90c3d44bc6a108a3bdd68a228af3fd))
- *(import)* The projects page imports a collection as a new project, named after it, which takes it in once open ([#65](https://github.com/vicanso/cyberapi/issues/65)) - ([aeed208](https://github.com/vicanso/cyberapi/commit/aeed208ee214c155ca3d3095fbe89eec0d1373bf))
- *(import)* Postman's and Insomnia's GraphQL requests come in as GraphQL bodies - ([79f4bfa](https://github.com/vicanso/cyberapi/commit/79f4bfa58116da14e0c31d609abfb18af37c06c4))
- *(keys)* Cmd/Ctrl-F finds an API and Cmd/Ctrl-L goes to the address in a project, and the tree deletes with Delete and duplicates with Cmd/Ctrl-D ([#64](https://github.com/vicanso/cyberapi/issues/64)) - ([65dd6dd](https://github.com/vicanso/cyberapi/commit/65dd6dd9f1e6f0155055f7da68d99e4fb6ff44c9))
- *(release)* A version's CHANGELOG section is its release's text, and the update dialog shows it without the heading its title repeats - ([bb65106](https://github.com/vicanso/cyberapi/commit/bb651060623af986532e2decad6e2b1444781627))
- *(request)* An API can set its own timeouts, HTTP version, redirects and certificate checks in a Settings tab, each left alone following the settings; a 302 not followed opens it (#71, batch 4 step 2) - ([5916e78](https://github.com/vicanso/cyberapi/commit/5916e78b61711af82759c89490a2f1023b9c9e61))
- *(request)* A DELETE has a Body tab and sends its body, and a cURL command's body its method does not send is kept and said ([#62](https://github.com/vicanso/cyberapi/issues/62)) - ([8013268](https://github.com/vicanso/cyberapi/commit/801326856c9b3f54245500e130d067338c1a753a))
- *(response)* Details shows the request as it went out — every header said where it came from, the engine's too, and the body — its secrets masked till shown ([#58](https://github.com/vicanso/cyberapi/issues/58)) - ([13fc381](https://github.com/vicanso/cyberapi/commit/13fc381a8d80af41375cd0e252326c8d88f6ce41))
- *(response)* A JSON response narrows to what a JSONPath matches, in Pretty and Tree, the path kept per API ([#63](https://github.com/vicanso/cyberapi/issues/63)) - ([45415d1](https://github.com/vicanso/cyberapi/commit/45415d11c5b0c21579ff518cd3c21fa3b9a3e7c7))
- *(response)* An image can be fitted or zoomed, shows its format and size and has open and save; other bytes show as hex - ([b383545](https://github.com/vicanso/cyberapi/commit/b38354502c53008fdb6fe3827e406d3c2ec3820c))
- *(response)* A body typed as no more than bytes is told an image or a PDF by its first bytes, and is saved and opened as one - ([84e6d1c](https://github.com/vicanso/cyberapi/commit/84e6d1c715ad2c6f36cc7f65527217a6365ea10d))
- *(response)* JSON opens raw by default, beside pretty and tree, and a line too long to wrap scrolls sideways ([#51](https://github.com/vicanso/cyberapi/issues/51)) - ([cf2d908](https://github.com/vicanso/cyberapi/commit/cf2d9086c75f600ca23c2ab16706194ea52b656b))
- *(sse)* The events list has an ID column when the stream gives ids, and the picked event shows its id and the reconnection time it asked for ([#72](https://github.com/vicanso/cyberapi/issues/72)) - ([2c1da8c](https://github.com/vicanso/cyberapi/commit/2c1da8c840d6c5b9bc2d465d03c1601c925dcdc1))
- *(sse)* An event stream shows as it comes — each event with its time, type and data — until the server ends it or the reader stops it, and is kept; through the bridge too - ([aea82b3](https://github.com/vicanso/cyberapi/commit/aea82b32f0d50a9bc8d11c40425ad06191eb28cb))
- *(store)* MCP tokens of an account — issued once with a name, a lifetime and whether they may send, kept as a hash, revoked by their owner - ([8787200](https://github.com/vicanso/cyberapi/commit/87872006015c0b914813577092babdf167f40830))
- *(sync)* Clients name the shape they keep projects in, and a bridge refuses changes to projects from an older one; requests keep the fields a newer version wrote (batch 4, step 1) - ([c134894](https://github.com/vicanso/cyberapi/commit/c1348940f9e232212f14f9e71f6e8183d674cee2))
- *(sync)* A server project whose server cannot be reached says so where its sync button is, in the title bar and on its card, and the server is asked again until it answers - ([1d38dc3](https://github.com/vicanso/cyberapi/commit/1d38dc3034fe373a6d37de833a95c4df5984a24a))
- *(template)* Uuid, random, randomString, now, hmacSha256 and urlEncode, each send drawing its own random values ([#67](https://github.com/vicanso/cyberapi/issues/67)) - ([d1b3849](https://github.com/vicanso/cyberapi/commit/d1b38490e931026f339f8ac2028dbfdfbc7ce51b))
- *(update)* A chip in the title bar for a newer release, its dialog, Check for Updates in the menu and the settings, and the switch for the check at start - ([6f1391a](https://github.com/vicanso/cyberapi/commit/6f1391a4bb1cae878f96b9f95492c2209c61823e))
- *(update)* The desktop checks for a newer release, downloads its package, checks the sum and installs it — on macOS in place - ([a804cc2](https://github.com/vicanso/cyberapi/commit/a804cc201173c6d35977ee8d4445a44f145f8ebd))

### 🐛 Bug Fixes

- *(dialog)* A field at the top or bottom of a dialog shows its whole focus ring, not one cut off at the body's edge - ([f143ffe](https://github.com/vicanso/cyberapi/commit/f143ffe43bc3c42bb15513265380447d96c08659))
- *(editor)* Server reflection and Fetch schema use the address still being typed, and ask for one when there is none ([#56](https://github.com/vicanso/cyberapi/issues/56)) - ([162379f](https://github.com/vicanso/cyberapi/commit/162379f999a0d8ae9655b6743280b3859e67ed6c))
- *(editor)* A cURL command typed in the URL field and sent with Enter goes to its own URL, not as the URL ([#55](https://github.com/vicanso/cyberapi/issues/55)) - ([f56f6a2](https://github.com/vicanso/cyberapi/commit/f56f6a2e1bb7bd3a02efa6338f12b58c8f4773c2))
- *(import)* A clipboard or a text that starts with Chinese no longer crashes the import dialog - ([286d87b](https://github.com/vicanso/cyberapi/commit/286d87bfe62f1bda508f4b3a7efbd6c45f0c7ba7))
- *(response)* The tree reads the whole JSON body, not the first megabyte the text views show, and says when a body is too large for one or not JSON ([#57](https://github.com/vicanso/cyberapi/issues/57)) - ([66fc301](https://github.com/vicanso/cyberapi/commit/66fc301e7d5dcee7ed12ef3d4a64363535151da8))
- *(send)* A global header without a name or a value is not sent, and the dialog says so ([#50](https://github.com/vicanso/cyberapi/issues/50)) - ([f02add2](https://github.com/vicanso/cyberapi/commit/f02add2ec5245065b1464e7ccd08d66ea7c25353))
- *(send)* A URI whose environment variable is not enabled says so by name, not as a broken URL ([#50](https://github.com/vicanso/cyberapi/issues/50)) - ([be8bcbd](https://github.com/vicanso/cyberapi/commit/be8bcbdc8042b5e39d6884114d9afe97f201e5f0))
- *(server)* A server project's kept copy opens within two seconds when the bridge does not answer, at once when it is known to be out of reach - ([5110afb](https://github.com/vicanso/cyberapi/commit/5110afbd55fcfc1e265d7b2c1d15f6706b8700d9))
- *(server)* A project opens at once after the start, without waiting for the bridge to answer about the kept session - ([2d5f743](https://github.com/vicanso/cyberapi/commit/2d5f7436169620d95b46eeb3685f40c5617b5072))
- *(server)* A team made on the desktop is a new project's choice at once, not after a restart - ([cee91c7](https://github.com/vicanso/cyberapi/commit/cee91c7686969a59c3d015cea745db137b59930b))
- *(sse)* An event stream whose server says its encoding is none (GraphQL Yoga) shows as it comes - ([49093e8](https://github.com/vicanso/cyberapi/commit/49093e80e4c7eb4b5bf7f50b01babcf765ebf033))
- *(sync)* A server out of reach is asked again 10 s after, then twice as long after each failure up to five minutes; the desktop polls an open server project every 30 s - ([da74aa0](https://github.com/vicanso/cyberapi/commit/da74aa0f2a740c00238b70e1ccc282c0993c517c))
- *(tree)* A project opened again shows the API it was left on, scrolled into view however far down the tree - ([db4eb43](https://github.com/vicanso/cyberapi/commit/db4eb436360f9267476e75b7abdb3936da54e624))
- *(web)* An unsynced API's responses stay while the project is open and go into the history with the sync; the note says why one is not kept (#52, #53) - ([120c533](https://github.com/vicanso/cyberapi/commit/120c533ca6af8ffc04d5556b1ea4ecc1c86867ee))

### 📚 Documentation

- *(deploy)* AI assistants over MCP — tokens, what the tools read and send, what is masked, in both languages - ([158f416](https://github.com/vicanso/cyberapi/commit/158f416560ce96cd2f44ff0137e570a031ee9588))
- *(deploy)* What a release does not have yet is marked with the version it comes in, and a version bump moves the examples along ([#54](https://github.com/vicanso/cyberapi/issues/54)) - ([1f45283](https://github.com/vicanso/cyberapi/commit/1f452836bd3b57dcb9cec833588a8d1af45b2531))
- *(readme)* The feature list catches up with what the app does, in both languages - ([164a0d6](https://github.com/vicanso/cyberapi/commit/164a0d66e766286786f3950a872e4a4af5f97ccd))
- A short feature list on the front page, the whole one in docs/FEATURES.md - ([2bed1fb](https://github.com/vicanso/cyberapi/commit/2bed1fb896a12d9868e9b91dc473f3614faeb52f))
- Bring the design docs up to the folder settings, auth and named environments - ([84fd7c6](https://github.com/vicanso/cyberapi/commit/84fd7c6c0a5b527031e1d72ab3a47562d4555086))
- A diagram of the code and the data the desktop app and the web version share - ([fcd8633](https://github.com/vicanso/cyberapi/commit/fcd8633adeef1f33d9aefff4ebece2016565d5b5))
- Batch 4 is done - ([372be4c](https://github.com/vicanso/cyberapi/commit/372be4cd9d779a628f98092c03843d39160eedc0))
- #61a is done - ([bc1c0f9](https://github.com/vicanso/cyberapi/commit/bc1c0f9dc02244e3e18c71e97d04b53c248d7a27))
- #66 is done - ([a753518](https://github.com/vicanso/cyberapi/commit/a7535186f9bf639a711440049c53ee4404b1e9e5))
- #66a is done - ([73eff61](https://github.com/vicanso/cyberapi/commit/73eff610fc84be65626943d677c8c9b14098a2b0))
- #71 is done, and batch 4 no longer keeps released clients in step beyond its first step - ([f932b00](https://github.com/vicanso/cyberapi/commit/f932b0052c4bf47b9a4f026204a724694b0899db))
- Batch 4's questions are settled as suggested, and its first step is done - ([5119d6a](https://github.com/vicanso/cyberapi/commit/5119d6a2d138be8b2ed5723264e1286b106158e5))
- The design of batch 4 — per-API settings, auth types and inheritance, named environments — with the questions to settle first (#71, #66, #61) - ([a823b00](https://github.com/vicanso/cyberapi/commit/a823b00fedd4468dbf256809e234043394f487cb))
- Batch 3 of the issue plan is done — #70 and #60 - ([b9cf661](https://github.com/vicanso/cyberapi/commit/b9cf6611a24f52cc799f1d910ebcf834a490731f))
- Batch 2 of the issue plan is done — #63, #58 and #69 - ([4addaa1](https://github.com/vicanso/cyberapi/commit/4addaa1ea8ad9a166c062a38a852e2fbfb3f7cc8))
- Batch 1 of the issue plan is done — #67, #65 and #59, a URL import left for later - ([b4ed785](https://github.com/vicanso/cyberapi/commit/b4ed785fabb773d36067260bfbff1d8c778e7031))
- The plan for the issues from #55 on — what is done, the search button held back, and the four batches still to do - ([b374d3a](https://github.com/vicanso/cyberapi/commit/b374d3a1c766b4857ad30b191c739627e812b578))
- GRPC server streaming and GraphQL subscriptions over event streams, in both READMEs and CLAUDE.md - ([feb76a1](https://github.com/vicanso/cyberapi/commit/feb76a1d2414a917b9c797bbc1c6c739cbe605f9))
- Server-sent events, in both READMEs, both deployment guides and CLAUDE.md - ([b57517d](https://github.com/vicanso/cyberapi/commit/b57517d4171bdf3042d571464ed49bb7efbe4e65))
- GRPC calls, in both READMEs and CLAUDE.md - ([7528d2b](https://github.com/vicanso/cyberapi/commit/7528d2b1660230504cc2f7610f198f6b48b8a2a6))
- GraphQL bodies and schema completion, in both READMEs and CLAUDE.md - ([72bca40](https://github.com/vicanso/cyberapi/commit/72bca4024997cd244b7c91579a6f511148c22a49))

### 🧪 Testing

- *(http)* An event stream's arrivals are checked to rise, not to be 100 ms apart, which a busy CI machine does not see - ([0adbde8](https://github.com/vicanso/cyberapi/commit/0adbde8906ea6f56ce5f482dcb67e895a1f1e9a0))

## [0.2.2](https://github.com/vicanso/cyberapi/compare/v0.2.1..v0.2.2) - 2026-10-25

### ⛰️  Features

- *(account)* An MCP Tokens dialog — issue a token with a lifetime and leave to send, copy it and the Claude Code line once, revoke after asking - ([50df22c](https://github.com/vicanso/cyberapi/commit/50df22c0e6492217fa27bb05aeef915a583d5dac))
- *(auth)* A folder's settings dialog sets its auth and headers, a project auth dialog the project's, and an API that inherits says what it signs in with and where from (#66, batch 4 step 4, the dialogs) - ([cce2ba0](https://github.com/vicanso/cyberapi/commit/cce2ba0793a12f8aeb7444d6825298413357829b))
- *(auth)* Folders and projects set auth for their APIs, and folders' headers too, kept beside the tree in every store, synced, backed up and exported; an API that inherits signs in as the nearest folder that says, else the project (#66, batch 4 step 4, storage and sending) - ([420b28d](https://github.com/vicanso/cyberapi/commit/420b28dff18ba0f197bbe67bcbb8769910425aea))
- *(auth)* An API signs in with Basic, a bearer token or an API key in a header or the query, or inherits, its values templates and its secrets masked; the old Basic list is read as Basic and no longer written (#66, batch 4 step 3) - ([7235d85](https://github.com/vicanso/cyberapi/commit/7235d8555dca83cf6bfb5d8472e24322028227f2))
- *(bridge)* An MCP server at /v1/mcp — an account's token reads its projects, APIs, variables and history with secrets masked, and sends only when issued to - ([92588b3](https://github.com/vicanso/cyberapi/commit/92588b3fb5b3e4ce7bd5dcdf763ff8e08b53a091))
- *(bridge)* Requests reach private networks by default, never the bridge's own host or link-local, with --public-only for the strict policy, and a refusal names the address - ([e49bc32](https://github.com/vicanso/cyberapi/commit/e49bc32ae6a055c9193856c30c31bfd0a49db0e5))
- *(bridge)* --base-path mounts the page and the API under a prefix with the cookie kept to it, and a sign-in is kept 30 days unless unticked - ([aa394d4](https://github.com/vicanso/cyberapi/commit/aa394d46cff283e2987d3802454cd5242d1b7049))
- *(build)* A nightly is versioned as the next patch's pre-release with its day and commit, and every build reports its commit ([#54](https://github.com/vicanso/cyberapi/issues/54)) - ([397b989](https://github.com/vicanso/cyberapi/commit/397b98968c21c0033ef28ac0474b2630ce9f236f))
- *(code)* A request copies as HTTPie, JavaScript fetch, Python requests or Go net/http code as well as cURL, from the response's and the tree's menus ([#69](https://github.com/vicanso/cyberapi/issues/69)) - ([98a24a1](https://github.com/vicanso/cyberapi/commit/98a24a1701834f771a353ac28c7d42ca8792fe3f))
- *(core)* The rules of the update check: latest.json, which version is newer, this machine's package, its sum - ([5c4eb70](https://github.com/vicanso/cyberapi/commit/5c4eb70f72e5732832c4b0eb5567fb9958405787))
- *(editor)* The request column's width presets are one menu beside the tabs, saying the share it is at, so the five tabs fit a narrow column - ([59d9660](https://github.com/vicanso/cyberapi/commit/59d9660287a588334fa9d5f953b7485765483fa7))
- *(editor)* A GraphQL endpoint's schema, fetched by introspection, completes the query's fields, arguments and enum values - ([5b73f0b](https://github.com/vicanso/cyberapi/commit/5b73f0b62b3d95c64c9d2572f3708e470fff92b5))
- *(editor)* A GraphQL body — query, variables and operation, sent as JSON by a POST and as parameters by a GET, the query highlighted, a response's errors shown - ([7ed449c](https://github.com/vicanso/cyberapi/commit/7ed449cb48ca1d9b523724fad4869f3f9dbd3a66))
- *(editor)* A query typed or pasted into the URI moves to the Query list as the field is committed ([#50](https://github.com/vicanso/cyberapi/issues/50)) - ([137a858](https://github.com/vicanso/cyberapi/commit/137a858a722338d9575f65a58c56884aecf30b4e))
- *(graphql)* The schema chip opens the schema to browse — types, fields, arguments and what they are for — a field clicked going into the query ([#70](https://github.com/vicanso/cyberapi/issues/70)) - ([38e7c25](https://github.com/vicanso/cyberapi/commit/38e7c25c4b24768a73ab3d64532ac45490224ba2))
- *(graphql)* A response's errors are marked in the query where their locations point, while the query is the one sent ([#70](https://github.com/vicanso/cyberapi/issues/70)) - ([4c148ad](https://github.com/vicanso/cyberapi/commit/4c148ad2fa8ef00ed15bb63af0e903cf1b5a9c09))
- *(graphql)* Format indents the query too, a field a line, its comments kept, and leaves a query not complete as it is, saying why ([#70](https://github.com/vicanso/cyberapi/issues/70)) - ([7ba0e05](https://github.com/vicanso/cyberapi/commit/7ba0e053e725cae04f53b47abdcf4e899c657dad))
- *(graphql)* A subscription asks for an event stream, which it then shows as it comes - ([abefb38](https://github.com/vicanso/cyberapi/commit/abefb382e643cf3ac8dbb32903d6f564bfc485e1))
- *(grpc)* The address field asks for host:port, and a call's response has no Cookies tab and calls its headers metadata ([#73](https://github.com/vicanso/cyberapi/issues/73)) - ([b486805](https://github.com/vicanso/cyberapi/commit/b486805fb815550846c62cef17ae634788c82275))
- *(grpc)* Server-streaming calls — the replies show as they come, each with its time, until the stream ends or is stopped, and are kept a line each - ([77305d5](https://github.com/vicanso/cyberapi/commit/77305d530bcb68469d3c059759ec2ed14053fa7b))
- *(grpc)* Unary gRPC calls — methods from server reflection or .proto files, a JSON message encoded with the definitions the API keeps, the reply and its status read back - ([fd13488](https://github.com/vicanso/cyberapi/commit/fd134880347c3808ce50f48dbba6b81d0d5b6e5e))
- *(history)* Each entry shows the method and path it was sent to, and the menu says picking one puts its request back ([#68](https://github.com/vicanso/cyberapi/issues/68)) - ([46b885b](https://github.com/vicanso/cyberapi/commit/46b885b666d431004b7b63822d1aa09038167e24))
- *(http)* The desktop's requests go through an HTTP or SOCKS5 proxy, set in the settings or taken from the environment; the bridge goes straight to every server ([#60](https://github.com/vicanso/cyberapi/issues/60)) - ([03da11a](https://github.com/vicanso/cyberapi/commit/03da11a5641c5b866cccd70f188ca48254054cf2))
- *(http)* Zstd bodies are decoded and asked for, and a body encoded several times is decoded layer by layer - ([afc1328](https://github.com/vicanso/cyberapi/commit/afc1328827dc9fceffbb8be23792144c1b545577))
- *(http)* The trailers after a response body are kept, where a gRPC call's status is - ([7208032](https://github.com/vicanso/cyberapi/commit/720803262635b9abbb6b31ac92ae3d0759153f3f))
- *(import)* Swagger and OpenAPI documents written in YAML import as their JSON would, and a YAML one on the clipboard fills the dialog ([#59](https://github.com/vicanso/cyberapi/issues/59)) - ([9192d62](https://github.com/vicanso/cyberapi/commit/9192d62cbc90c3d44bc6a108a3bdd68a228af3fd))
- *(import)* The projects page imports a collection as a new project, named after it, which takes it in once open ([#65](https://github.com/vicanso/cyberapi/issues/65)) - ([aeed208](https://github.com/vicanso/cyberapi/commit/aeed208ee214c155ca3d3095fbe89eec0d1373bf))
- *(import)* Postman's and Insomnia's GraphQL requests come in as GraphQL bodies - ([79f4bfa](https://github.com/vicanso/cyberapi/commit/79f4bfa58116da14e0c31d609abfb18af37c06c4))
- *(keys)* Cmd/Ctrl-F finds an API and Cmd/Ctrl-L goes to the address in a project, and the tree deletes with Delete and duplicates with Cmd/Ctrl-D ([#64](https://github.com/vicanso/cyberapi/issues/64)) - ([65dd6dd](https://github.com/vicanso/cyberapi/commit/65dd6dd9f1e6f0155055f7da68d99e4fb6ff44c9))
- *(release)* A version's CHANGELOG section is its release's text, and the update dialog shows it without the heading its title repeats - ([bb65106](https://github.com/vicanso/cyberapi/commit/bb651060623af986532e2decad6e2b1444781627))
- *(request)* An API can set its own timeouts, HTTP version, redirects and certificate checks in a Settings tab, each left alone following the settings; a 302 not followed opens it (#71, batch 4 step 2) - ([5916e78](https://github.com/vicanso/cyberapi/commit/5916e78b61711af82759c89490a2f1023b9c9e61))
- *(request)* A DELETE has a Body tab and sends its body, and a cURL command's body its method does not send is kept and said ([#62](https://github.com/vicanso/cyberapi/issues/62)) - ([8013268](https://github.com/vicanso/cyberapi/commit/801326856c9b3f54245500e130d067338c1a753a))
- *(response)* Details shows the request as it went out — every header said where it came from, the engine's too, and the body — its secrets masked till shown ([#58](https://github.com/vicanso/cyberapi/issues/58)) - ([13fc381](https://github.com/vicanso/cyberapi/commit/13fc381a8d80af41375cd0e252326c8d88f6ce41))
- *(response)* A JSON response narrows to what a JSONPath matches, in Pretty and Tree, the path kept per API ([#63](https://github.com/vicanso/cyberapi/issues/63)) - ([45415d1](https://github.com/vicanso/cyberapi/commit/45415d11c5b0c21579ff518cd3c21fa3b9a3e7c7))
- *(response)* An image can be fitted or zoomed, shows its format and size and has open and save; other bytes show as hex - ([b383545](https://github.com/vicanso/cyberapi/commit/b38354502c53008fdb6fe3827e406d3c2ec3820c))
- *(response)* A body typed as no more than bytes is told an image or a PDF by its first bytes, and is saved and opened as one - ([84e6d1c](https://github.com/vicanso/cyberapi/commit/84e6d1c715ad2c6f36cc7f65527217a6365ea10d))
- *(response)* JSON opens raw by default, beside pretty and tree, and a line too long to wrap scrolls sideways ([#51](https://github.com/vicanso/cyberapi/issues/51)) - ([cf2d908](https://github.com/vicanso/cyberapi/commit/cf2d9086c75f600ca23c2ab16706194ea52b656b))
- *(sse)* The events list has an ID column when the stream gives ids, and the picked event shows its id and the reconnection time it asked for ([#72](https://github.com/vicanso/cyberapi/issues/72)) - ([2c1da8c](https://github.com/vicanso/cyberapi/commit/2c1da8c840d6c5b9bc2d465d03c1601c925dcdc1))
- *(sse)* An event stream shows as it comes — each event with its time, type and data — until the server ends it or the reader stops it, and is kept; through the bridge too - ([aea82b3](https://github.com/vicanso/cyberapi/commit/aea82b32f0d50a9bc8d11c40425ad06191eb28cb))
- *(store)* MCP tokens of an account — issued once with a name, a lifetime and whether they may send, kept as a hash, revoked by their owner - ([8787200](https://github.com/vicanso/cyberapi/commit/87872006015c0b914813577092babdf167f40830))
- *(sync)* Clients name the shape they keep projects in, and a bridge refuses changes to projects from an older one; requests keep the fields a newer version wrote (batch 4, step 1) - ([c134894](https://github.com/vicanso/cyberapi/commit/c1348940f9e232212f14f9e71f6e8183d674cee2))
- *(sync)* A server project whose server cannot be reached says so where its sync button is, in the title bar and on its card, and the server is asked again until it answers - ([1d38dc3](https://github.com/vicanso/cyberapi/commit/1d38dc3034fe373a6d37de833a95c4df5984a24a))
- *(template)* Uuid, random, randomString, now, hmacSha256 and urlEncode, each send drawing its own random values ([#67](https://github.com/vicanso/cyberapi/issues/67)) - ([d1b3849](https://github.com/vicanso/cyberapi/commit/d1b38490e931026f339f8ac2028dbfdfbc7ce51b))
- *(update)* A chip in the title bar for a newer release, its dialog, Check for Updates in the menu and the settings, and the switch for the check at start - ([6f1391a](https://github.com/vicanso/cyberapi/commit/6f1391a4bb1cae878f96b9f95492c2209c61823e))
- *(update)* The desktop checks for a newer release, downloads its package, checks the sum and installs it — on macOS in place - ([a804cc2](https://github.com/vicanso/cyberapi/commit/a804cc201173c6d35977ee8d4445a44f145f8ebd))

### 🐛 Bug Fixes

- *(dialog)* A field at the top or bottom of a dialog shows its whole focus ring, not one cut off at the body's edge - ([f143ffe](https://github.com/vicanso/cyberapi/commit/f143ffe43bc3c42bb15513265380447d96c08659))
- *(editor)* Server reflection and Fetch schema use the address still being typed, and ask for one when there is none ([#56](https://github.com/vicanso/cyberapi/issues/56)) - ([162379f](https://github.com/vicanso/cyberapi/commit/162379f999a0d8ae9655b6743280b3859e67ed6c))
- *(editor)* A cURL command typed in the URL field and sent with Enter goes to its own URL, not as the URL ([#55](https://github.com/vicanso/cyberapi/issues/55)) - ([f56f6a2](https://github.com/vicanso/cyberapi/commit/f56f6a2e1bb7bd3a02efa6338f12b58c8f4773c2))
- *(import)* A clipboard or a text that starts with Chinese no longer crashes the import dialog - ([286d87b](https://github.com/vicanso/cyberapi/commit/286d87bfe62f1bda508f4b3a7efbd6c45f0c7ba7))
- *(response)* The tree reads the whole JSON body, not the first megabyte the text views show, and says when a body is too large for one or not JSON ([#57](https://github.com/vicanso/cyberapi/issues/57)) - ([66fc301](https://github.com/vicanso/cyberapi/commit/66fc301e7d5dcee7ed12ef3d4a64363535151da8))
- *(send)* A global header without a name or a value is not sent, and the dialog says so ([#50](https://github.com/vicanso/cyberapi/issues/50)) - ([f02add2](https://github.com/vicanso/cyberapi/commit/f02add2ec5245065b1464e7ccd08d66ea7c25353))
- *(send)* A URI whose environment variable is not enabled says so by name, not as a broken URL ([#50](https://github.com/vicanso/cyberapi/issues/50)) - ([be8bcbd](https://github.com/vicanso/cyberapi/commit/be8bcbdc8042b5e39d6884114d9afe97f201e5f0))
- *(server)* A server project's kept copy opens within two seconds when the bridge does not answer, at once when it is known to be out of reach - ([5110afb](https://github.com/vicanso/cyberapi/commit/5110afbd55fcfc1e265d7b2c1d15f6706b8700d9))
- *(server)* A project opens at once after the start, without waiting for the bridge to answer about the kept session - ([2d5f743](https://github.com/vicanso/cyberapi/commit/2d5f7436169620d95b46eeb3685f40c5617b5072))
- *(server)* A team made on the desktop is a new project's choice at once, not after a restart - ([cee91c7](https://github.com/vicanso/cyberapi/commit/cee91c7686969a59c3d015cea745db137b59930b))
- *(sse)* An event stream whose server says its encoding is none (GraphQL Yoga) shows as it comes - ([49093e8](https://github.com/vicanso/cyberapi/commit/49093e80e4c7eb4b5bf7f50b01babcf765ebf033))
- *(sync)* A server out of reach is asked again 10 s after, then twice as long after each failure up to five minutes; the desktop polls an open server project every 30 s - ([da74aa0](https://github.com/vicanso/cyberapi/commit/da74aa0f2a740c00238b70e1ccc282c0993c517c))
- *(tree)* A project opened again shows the API it was left on, scrolled into view however far down the tree - ([db4eb43](https://github.com/vicanso/cyberapi/commit/db4eb436360f9267476e75b7abdb3936da54e624))
- *(web)* An unsynced API's responses stay while the project is open and go into the history with the sync; the note says why one is not kept (#52, #53) - ([120c533](https://github.com/vicanso/cyberapi/commit/120c533ca6af8ffc04d5556b1ea4ecc1c86867ee))

### 📚 Documentation

- *(deploy)* AI assistants over MCP — tokens, what the tools read and send, what is masked, in both languages - ([158f416](https://github.com/vicanso/cyberapi/commit/158f416560ce96cd2f44ff0137e570a031ee9588))
- *(deploy)* What a release does not have yet is marked with the version it comes in, and a version bump moves the examples along ([#54](https://github.com/vicanso/cyberapi/issues/54)) - ([1f45283](https://github.com/vicanso/cyberapi/commit/1f452836bd3b57dcb9cec833588a8d1af45b2531))
- *(readme)* The feature list catches up with what the app does, in both languages - ([164a0d6](https://github.com/vicanso/cyberapi/commit/164a0d66e766286786f3950a872e4a4af5f97ccd))
- #66 is done - ([a753518](https://github.com/vicanso/cyberapi/commit/a7535186f9bf639a711440049c53ee4404b1e9e5))
- #66a is done - ([73eff61](https://github.com/vicanso/cyberapi/commit/73eff610fc84be65626943d677c8c9b14098a2b0))
- #71 is done, and batch 4 no longer keeps released clients in step beyond its first step - ([f932b00](https://github.com/vicanso/cyberapi/commit/f932b0052c4bf47b9a4f026204a724694b0899db))
- Batch 4's questions are settled as suggested, and its first step is done - ([5119d6a](https://github.com/vicanso/cyberapi/commit/5119d6a2d138be8b2ed5723264e1286b106158e5))
- The design of batch 4 — per-API settings, auth types and inheritance, named environments — with the questions to settle first (#71, #66, #61) - ([a823b00](https://github.com/vicanso/cyberapi/commit/a823b00fedd4468dbf256809e234043394f487cb))
- Batch 3 of the issue plan is done — #70 and #60 - ([b9cf661](https://github.com/vicanso/cyberapi/commit/b9cf6611a24f52cc799f1d910ebcf834a490731f))
- Batch 2 of the issue plan is done — #63, #58 and #69 - ([4addaa1](https://github.com/vicanso/cyberapi/commit/4addaa1ea8ad9a166c062a38a852e2fbfb3f7cc8))
- Batch 1 of the issue plan is done — #67, #65 and #59, a URL import left for later - ([b4ed785](https://github.com/vicanso/cyberapi/commit/b4ed785fabb773d36067260bfbff1d8c778e7031))
- The plan for the issues from #55 on — what is done, the search button held back, and the four batches still to do - ([b374d3a](https://github.com/vicanso/cyberapi/commit/b374d3a1c766b4857ad30b191c739627e812b578))
- GRPC server streaming and GraphQL subscriptions over event streams, in both READMEs and CLAUDE.md - ([feb76a1](https://github.com/vicanso/cyberapi/commit/feb76a1d2414a917b9c797bbc1c6c739cbe605f9))
- Server-sent events, in both READMEs, both deployment guides and CLAUDE.md - ([b57517d](https://github.com/vicanso/cyberapi/commit/b57517d4171bdf3042d571464ed49bb7efbe4e65))
- GRPC calls, in both READMEs and CLAUDE.md - ([7528d2b](https://github.com/vicanso/cyberapi/commit/7528d2b1660230504cc2f7610f198f6b48b8a2a6))
- GraphQL bodies and schema completion, in both READMEs and CLAUDE.md - ([72bca40](https://github.com/vicanso/cyberapi/commit/72bca4024997cd244b7c91579a6f511148c22a49))

### 🧪 Testing

- *(http)* An event stream's arrivals are checked to rise, not to be 100 ms apart, which a busy CI machine does not see - ([0adbde8](https://github.com/vicanso/cyberapi/commit/0adbde8906ea6f56ce5f482dcb67e895a1f1e9a0))

## [0.2.1](https://github.com/vicanso/cyberapi/compare/v0.2.0..v0.2.1) - 2026-10-24

### ⛰️  Features

- *(pins)* The pins are tabs of their own in the title bar, and the selected API ends the path before them - ([a374b83](https://github.com/vicanso/cyberapi/commit/a374b8346a0ebf69cb703d0ab3e5b1f6c1eeb992))
- *(release)* SHA256SUMS and latest.json beside the packages, and no docker build records among them - ([e01161b](https://github.com/vicanso/cyberapi/commit/e01161b4620657ed8e924fef6a1b32e512f53045))

### 🐛 Bug Fixes

- *(i18n)* One word for a JSON field and item, quotes and wording aligned between Chinese and English - ([95362fd](https://github.com/vicanso/cyberapi/commit/95362fd08789f7fa87c21a4a0372c8bad190e65d))
- *(settings)* The window section says it reopens as it was left, and what its settings still decide - ([084396a](https://github.com/vicanso/cyberapi/commit/084396a7280e45815ae5fc0a16fd519d4c462849))
- *(test)* The paste key and the download folder tests hold on Linux too - ([5d9469a](https://github.com/vicanso/cyberapi/commit/5d9469ade541cde57e03300feac978a8c252c0f7))
- *(title)* The path ends at the project; the selected API is the tree's row and the open pin - ([ca5e5ba](https://github.com/vicanso/cyberapi/commit/ca5e5ba7d6d78e18cb72a00b639c746fa8e272fd))
- *(window)* A large window keeps its size, and a zoomed one opens zoomed over the size it returns to - ([19f0851](https://github.com/vicanso/cyberapi/commit/19f085140d6f2a4829a3e62d2a7754a99e8292ea))

### 📚 Documentation

- README in English and Chinese, and a deployment guide for the web version in both - ([269ea3e](https://github.com/vicanso/cyberapi/commit/269ea3e0c2aa64c08f7b841fdf73e655c01ac09e))

## [0.2.0] - 2026-10-24

### ⛰️  Features

- *(bridge)* Accounts come from invitation links - ([ed6894b](https://github.com/vicanso/cyberapi/commit/ed6894b2feac7d68c3f148e46d789b8476ae1bb5))
- *(bridge)* One setup, slower guessing, old logins forgotten - ([d6ef0ba](https://github.com/vicanso/cyberapi/commit/d6ef0ba9f289d41d0fb00ad5d89acca50e6c2e32))
- *(bridge)* Send for the browser, only where it may - ([2aedb28](https://github.com/vicanso/cyberapi/commit/2aedb28dcfc22fecb700b83e74461530b4601453))
- *(bridge)* The browser build's server, and the store over it - ([3d30609](https://github.com/vicanso/cyberapi/commit/3d30609d814ff1b636f962703440a37aeb950d63))
- *(core)* What a copy of a server project does, decided in one place - ([548eb94](https://github.com/vicanso/cyberapi/commit/548eb940aa6a75d0ba79671ced5ff683a6c9264c))
- *(core)* Template functions, request preparation, responses and cURL - ([f716d39](https://github.com/vicanso/cyberapi/commit/f716d39a939c6c9434887e59b904421a54295bad))
- *(core)* The domain model and the project tree, with no I/O - ([795800b](https://github.com/vicanso/cyberapi/commit/795800bf02c1c8c9497c9d4dc3dcf7c409675537))
- *(dashboard)* Beside a server's projects, the desktop marks its own as this computer's and names the personal space - ([4b90952](https://github.com/vicanso/cyberapi/commit/4b9095238de9bec2dc1376b5f924c9f0a1251a55))
- *(dashboard)* A group of projects can be undone from its menu - ([4623e62](https://github.com/vicanso/cyberapi/commit/4623e62ec82a48742d8c8aa1760411a83fd24ba1))
- *(dashboard)* The project search clears with a button and counts what it found - ([1ea6198](https://github.com/vicanso/cyberapi/commit/1ea619801fb5568f6aa1b3dd52839f81f758a0c8))
- *(desktop)* The bridge's accounts and teams once signed in - ([6a8896e](https://github.com/vicanso/cyberapi/commit/6a8896ece754471c4b60f01253a006b6f8bfa561))
- *(desktop)* The signed-in account's server projects, copied and synced - ([ce76012](https://github.com/vicanso/cyberapi/commit/ce76012877dd3662a6453c958e38cc89f09c8897))
- *(desktop)* Sign in to one bridge from the settings - ([daf2b1c](https://github.com/vicanso/cyberapi/commit/daf2b1cc887bbafab5ddc70727a52f90e31f5802))
- *(editor)* The address bar names its environment in full - ([8d355da](https://github.com/vicanso/cyberapi/commit/8d355da16d7a5d56318310055a02547f779dd8ee))
- *(editor)* Hints while typing a template expression - ([8631761](https://github.com/vicanso/cyberapi/commit/8631761b6eef9422a212483609d0bb0424b41d70))
- *(gui)* The editor column at 30%, 50% or 70% - ([b162ffa](https://github.com/vicanso/cyberapi/commit/b162ffa79ffde0821041c657dfa23af580d0d686))
- *(gui)* Accounts, teams and access in the browser build - ([57c90e4](https://github.com/vicanso/cyberapi/commit/57c90e4205572e820d4aa4a7a075bda93afc3b1c))
- *(gui)* The settings dialog, and Ukrainian - ([f3cadbc](https://github.com/vicanso/cyberapi/commit/f3cadbc45002bbd828b9ae3b7820acff6e137353))
- *(gui)* A project's variables in dialogs - ([36fbb5e](https://github.com/vicanso/cyberapi/commit/36fbb5ef559af0ce0146d18d07ebe1462d1154bd))
- *(gui)* Edit, send and read requests, on both builds - ([f3b6825](https://github.com/vicanso/cyberapi/commit/f3b68250afd457d93a1ac2445d729900a5035a4d))
- *(gui)* Move by dragging, and the pins in the title bar - ([0dfaeb1](https://github.com/vicanso/cyberapi/commit/0dfaeb1d824bf5ce53ee1047d8d226868aa3db00))
- *(gui)* The workspace's tree — search, create, rename, pin and delete - ([bf232d9](https://github.com/vicanso/cyberapi/commit/bf232d9ef90f22448f6d7ea2055fdca669030af6))
- *(gui)* The workspace's state — its tree, and what the reader keeps of it - ([2e43b69](https://github.com/vicanso/cyberapi/commit/2e43b6902c7069c4b76ff7d69595ed87e575d173))
- *(gui)* The project list on the real store, in English and Chinese - ([d80ebe6](https://github.com/vicanso/cyberapi/commit/d80ebe6aefba42f05a0856841e081a7443c935e6))
- *(http)* HTTP/2, and limits on what one answer or reader takes - ([103d017](https://github.com/vicanso/cyberapi/commit/103d01772a9b409d771c2df0e2026e39af905c6a))
- *(http)* The engine every build sends through - ([2dae015](https://github.com/vicanso/cyberapi/commit/2dae015381d3c233602782a34533b0b861db30f8))
- *(pick)* A picker shows a chevron, so it reads as a choice - ([1861a35](https://github.com/vicanso/cyberapi/commit/1861a35f5c0a76d378e6d9ea63b590042476c0b6))
- *(pins)* A button lists every pin when the bar cannot show them all - ([e9d8f0b](https://github.com/vicanso/cyberapi/commit/e9d8f0bdec8cdc0be4efd7ceb740191f2f397252))
- *(response)* A redirect's status has a color of its own - ([b303620](https://github.com/vicanso/cyberapi/commit/b3036202abf30fdeb59b48edf23dbeb6d7433fdd))
- *(response)* An answer the history did not keep says so - ([4110ce3](https://github.com/vicanso/cyberapi/commit/4110ce30a59c7f821351932f02db771b11398609))
- *(service)* The send pipeline, shared by both builds - ([3fce905](https://github.com/vicanso/cyberapi/commit/3fce905da2bc69d6fdf6b7b01373e517c07846e4))
- *(settings)* Text sizes, redirects and certificates, laid out as zedis's - ([f4b5f60](https://github.com/vicanso/cyberapi/commit/f4b5f60f7ad742e36b6b56995798bb933b57f658))
- *(startup)* The page for data that will not open follows the system and offers what to do - ([082979b](https://github.com/vicanso/cyberapi/commit/082979b43ade4836d0e6c4a3f10155542b3333d2))
- *(store)* The desktop's copies of server projects - ([955e8c7](https://github.com/vicanso/cyberapi/commit/955e8c79eca2cedd916b509debf61ad8809685ba))
- *(store)* A project's configuration, read and replaced whole - ([90aeaab](https://github.com/vicanso/cyberapi/commit/90aeaab45ecf6e807a4f71644b04aabb1b3df53b))
- *(store)* The directory of accounts, teams and grants - ([d3415de](https://github.com/vicanso/cyberapi/commit/d3415dea313efe73797f133571390bb2c45161bf))
- *(store)* Every API's response history, per reader - ([8234817](https://github.com/vicanso/cyberapi/commit/823481747f2420c77966351bfe379be535020666))
- *(store)* The Store traits, an in-memory backend, and the rules they share - ([4fc6390](https://github.com/vicanso/cyberapi/commit/4fc6390f3530a337d45fd3cf0539e01306433b4e))
- *(store-sql)* The bridge's store over PostgreSQL and MySQL, per account - ([8543397](https://github.com/vicanso/cyberapi/commit/85433971f9db00ff826df6dfd253d83e4cfe1a48))
- *(store-turso)* The desktop store, over the Tauri app's own tables - ([d8a11ab](https://github.com/vicanso/cyberapi/commit/d8a11ab32083a42f95ea2d8058c33840498000ae))
- *(sync)* APIs and folders a reader keeps to themselves in a server project - ([edba3dd](https://github.com/vicanso/cyberapi/commit/edba3dd9a2d1c942102dfb8d5e0532def23908ee))
- *(tree)* An API's pin shows only while its row is hovered - ([6f8936c](https://github.com/vicanso/cyberapi/commit/6f8936c400caf21fe90f6c434500e3c2d98683b7))
- *(tree)* A right-click below the rows offers what the + button does - ([becf4c6](https://github.com/vicanso/cyberapi/commit/becf4c6a74d2f45ae1ca18269730ae30a8571b43))
- *(web)* Server projects edited in a draft, synced when the reader asks - ([155dc17](https://github.com/vicanso/cyberapi/commit/155dc179dfd4098c2d3eadb8ac4187ec45657d74))
- *(web)* The browser build on the bridge, signed in by the page - ([465bf65](https://github.com/vicanso/cyberapi/commit/465bf6563f74bc003ee58c9ab4dd25d9ca1e48f6))
- *(workspace)* A viewer is told beside the project's name that changes are not kept - ([10e543b](https://github.com/vicanso/cyberapi/commit/10e543b038e36d7141f5689355efa185b20fb84d))
- *(workspace)* Pins open beside the tree, a pin icon, and where a redirect points - ([810b5d8](https://github.com/vicanso/cyberapi/commit/810b5d8ee640de43b8be747e07e1438c8c8563d7))
- *(workspace)* A copied cURL command pasted as a new API - ([a3cbddb](https://github.com/vicanso/cyberapi/commit/a3cbddb187ade64f0c746dd6c8d13accfefd3c54))
- Remember the window per monitor, and add a local JSON tree, local pins, and a macOS bundle - ([7a3a3a2](https://github.com/vicanso/cyberapi/commit/7a3a3a2c28d625007319a3e422e8dce617d91a0f))
- Paste cURL into a request, bulk-edit lists, and walk the tree from the keyboard - ([5b959b8](https://github.com/vicanso/cyberapi/commit/5b959b8f33d8e58b627427b08566a7069b3792ad))
- The new icon on every platform, and a nightly build of gpui - ([e1fa749](https://github.com/vicanso/cyberapi/commit/e1fa749cf122de30c1ad9ef4b6a30b80258569db))
- Finish the feature list, polish the UI, group the project list - ([ae99a65](https://github.com/vicanso/cyberapi/commit/ae99a65bd36c28c9b38749095737243680f06cf6))
- Clear the history and the view state of every project - ([5017150](https://github.com/vicanso/cyberapi/commit/50171504c4e5f44b3ed856460633f136b320c851))
- Attachments saved, big bodies kept small, NDJSON formatted - ([44625d6](https://github.com/vicanso/cyberapi/commit/44625d671a42e710e75f2f16627f19923a751f70))
- Packages for the desktop and the browser build - ([c529794](https://github.com/vicanso/cyberapi/commit/c52979492a58b4717f359a479d414a60980edfeb))
- Import, export and backup - ([065ca55](https://github.com/vicanso/cyberapi/commit/065ca5544e80b901b09b5359f3a677dbc02d6055))
- The cookie jar, kept and sent - ([53813f2](https://github.com/vicanso/cyberapi/commit/53813f2db9527478e76a391734d5de357d526d98))
- Project revisions, and the browser build sees other readers' changes - ([71f740d](https://github.com/vicanso/cyberapi/commit/71f740d288f1629c8edc67f141500a55971ab74e))
- Scaffold the GPUI rewrite with a desktop and a browser entry - ([b198f88](https://github.com/vicanso/cyberapi/commit/b198f88347c052604b757d6b3259950e4207b83a))

### 🐛 Bug Fixes

- *(bridge)* Box the history call's response - ([9b6a25a](https://github.com/vicanso/cyberapi/commit/9b6a25a8e3bf836d42b5661f55cc5094f9054cd7))
- *(cookies)* The jar's columns line up with their headings - ([b2c4bfb](https://github.com/vicanso/cyberapi/commit/b2c4bfb8f5b8ae8d67daeb2b7e2900803efb0f13))
- *(editor)* The address starts at the same place whatever the method - ([35925d0](https://github.com/vicanso/cyberapi/commit/35925d0e31c45e16e1163c892ea4d0ef46eaa627))
- *(editor)* The line between name and value stays put across the request's tabs - ([8a4eb11](https://github.com/vicanso/cyberapi/commit/8a4eb116ef315ecd724e57d0d6a8a2f9e0a93840))
- *(editor)* The body type menu marks the type in use, its confirm says what it does - ([cb8fc8c](https://github.com/vicanso/cyberapi/commit/cb8fc8c5375f472b0dcf6a10232ee861e2cec183))
- *(editor)* JSON is indented by four spaces everywhere - ([b915b7e](https://github.com/vicanso/cyberapi/commit/b915b7eba704526bef91374fdb1243add3e06272))
- *(http)* An HTTP/2 request ends when it is sent, not when its connection last wrote - ([ad96d7e](https://github.com/vicanso/cyberapi/commit/ad96d7ee635cee308db72732c03e1e26309acb5b))
- *(i18n)* A count of one reads in the singular in English - ([73d8edc](https://github.com/vicanso/cyberapi/commit/73d8edc532440745967db009c8307f0022670455))
- *(i18n)* The request's and the response's header tabs have one name - ([3624f95](https://github.com/vicanso/cyberapi/commit/3624f95eb0e820501eb8e0bfe7c5573a60426cf3))
- *(import)* Why a text cannot be imported is said in the reader's language - ([ee90152](https://github.com/vicanso/cyberapi/commit/ee9015226ff31de24176d09a650668e1f78b4f7e))
- *(menu)* No placeholder about variables on the project list - ([c1cfb9a](https://github.com/vicanso/cyberapi/commit/c1cfb9a3397583f73d58fe8fdaaf0ce46be85dd1))
- *(response)* Details leaves out what a failed request never had - ([16054fe](https://github.com/vicanso/cyberapi/commit/16054fe0fed6494abef89ca74e2fa7c1342be277))
- *(response)* A failed request shows how long it took, not a size of 0 B - ([23278f6](https://github.com/vicanso/cyberapi/commit/23278f6bc6c4bbdaad453880c7e25f7a617b8cd0))
- *(response)* The redirect note's button says it copies the address - ([ebb3cf9](https://github.com/vicanso/cyberapi/commit/ebb3cf948aee1372af57e34d62d8878b1d197ae4))
- *(server)* The signed-in account shows its login only where the name differs - ([402d43b](https://github.com/vicanso/cyberapi/commit/402d43b159843e79f2846af1d8236d0b1c9e8cc8))
- *(service)* An answer the history cannot keep is still one of its own - ([483701b](https://github.com/vicanso/cyberapi/commit/483701b783f603bf20e9dd6f5ad1631ef9d8e68e))
- *(settings)* The desktop's settings window opens in the interface's text size - ([1282bee](https://github.com/vicanso/cyberapi/commit/1282beeae23e6b9fc83ce5a29279a52a02622569))
- *(settings)* The text size steps stay under the pointer - ([344c29a](https://github.com/vicanso/cyberapi/commit/344c29a0ad97f6ef90fa4612807486a3ba926988))
- *(settings)* A new language redraws an open project without opening it again - ([4b56533](https://github.com/vicanso/cyberapi/commit/4b5653310bf27c5a2f6875f87962fad29e5e5ba8))
- *(settings)* The browser's settings dialog keeps its width while the text size changes - ([de0d2e4](https://github.com/vicanso/cyberapi/commit/de0d2e46aa11f52824b34dde228140deba1a3c1f))
- *(settings)* A long value under About wraps inside the dialog - ([655f8fe](https://github.com/vicanso/cyberapi/commit/655f8fe46b7c272ab8a6fbb6fb392d78a6eb231e))
- *(sync)* The conflict dialog's three choices are as wide as each other - ([01a1ac8](https://github.com/vicanso/cyberapi/commit/01a1ac890a3c71344ae2ca98f11037d227c7923b))
- *(sync)* The unsynced badge reads in the dark theme too - ([3aa9b58](https://github.com/vicanso/cyberapi/commit/3aa9b58475ac07022bb6f0f2d9789509fff770f7))
- *(teams)* A team just made stays selected - ([ebac1e0](https://github.com/vicanso/cyberapi/commit/ebac1e0fef00f2babade68ef0ca0835a09fb54b6))
- *(title)* Many pins no longer push the settings menu out of the window - ([73a1c9f](https://github.com/vicanso/cyberapi/commit/73a1c9f61b6d1572f555bbde992d8fb9002b276b))
- *(tree)* Collapse-all draws in rather than up and down - ([6e2b2a3](https://github.com/vicanso/cyberapi/commit/6e2b2a3ad3f70df8fab5312fe41f001d8f774b5f))
- *(ui)* Notifications come up in the bottom corner - ([f91cba3](https://github.com/vicanso/cyberapi/commit/f91cba3d286a4f59a58fa4a57e86a4472e5acf02))
- *(web)* An invitation link opened in a tab already on the page is read - ([3d8ae81](https://github.com/vicanso/cyberapi/commit/3d8ae81be2226d817ab00e86eaa99d624ad20c59))
- *(web)* The import dialog prefilled from the clipboard - ([2f6d19b](https://github.com/vicanso/cyberapi/commit/2f6d19b73f65bb97381a60e201b2f6a969bece42))
- *(web)* No pin keys shown where the browser takes them - ([d8ed534](https://github.com/vicanso/cyberapi/commit/d8ed5346ede39d132860ca6eadd53cdc69b7014a))
- *(workspace)* An empty project says what to start with, not to select an API - ([efd2eb7](https://github.com/vicanso/cyberapi/commit/efd2eb7b58ed17cdc202daf0b85c412a9b96f80a))
- Workspace tests can send without the app store - ([7bba6c9](https://github.com/vicanso/cyberapi/commit/7bba6c96b10b279bb2fc40028a73a326159feae8))
- First-launch storage, send-time settings, and request editing bugs - ([e6649d3](https://github.com/vicanso/cyberapi/commit/e6649d32530bcd1c53f6096c2228528b07d83800))

### 📚 Documentation

- Where notifications go, and a row the title bar will not shrink - ([0c511cc](https://github.com/vicanso/cyberapi/commit/0c511ccbf3c7b75c44e42a572ba5849bd1082a0a))
- The architecture of the rewrite, with its decisions settled - ([7c6337d](https://github.com/vicanso/cyberapi/commit/7c6337d25d944fdb18ed45ae43495035d5997d0d))

### 🧪 Testing

- *(sql)* Borrow the kept response in the access check - ([bed5654](https://github.com/vicanso/cyberapi/commit/bed5654e659e409f7d646f0c8e849419cf495f26))

### ⚙️ Miscellaneous Tasks

- *(release)* Make version writes the changelog with git-cliff, version-* bump the workspace version first - ([2eb38e9](https://github.com/vicanso/cyberapi/commit/2eb38e9df579f4f31d53ee53d208a7326f2a11f6))
- The browser build as a Docker image, pushed to Docker Hub - ([ab4fac2](https://github.com/vicanso/cyberapi/commit/ab4fac237cccbcdcd69cbdfd5242a738d5deeb00))
- The desktop app is CyberAPI.app, the Tauri app's name - ([dad02cf](https://github.com/vicanso/cyberapi/commit/dad02cfede0441782939e68b952c423b54842a23))
- GPUI Fast as the desktop's engine - ([5c44df8](https://github.com/vicanso/cyberapi/commit/5c44df833dccc6cfb0cc80f5e4aca5f2955d69a5))
- Pin cargo-bundle, more targets, Developer ID signing when set - ([456c19d](https://github.com/vicanso/cyberapi/commit/456c19d527e4ac3d20600d6e5288efca8cd5741b))
- The nightly build is main's - ([4685ac8](https://github.com/vicanso/cyberapi/commit/4685ac8ba162b487e5aa96b5cccd4bcc8ba6a3a7))
- Checks on every push, packages on every version tag - ([9366d22](https://github.com/vicanso/cyberapi/commit/9366d22a5e6f3417c2510dedf123d9cbccee3c15))

<!-- generated by git-cliff -->
