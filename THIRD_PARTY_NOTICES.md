# Third-party notices

Anvil ports code, tests, fixtures and prompts from the projects below. Each is used under the MIT License; their
notices follow, as that license requires.

## Gnosis

Anvil is a port of Gnosis, an Electron pull-request reviewer. Ported modules, tests and the frozen fixtures in
`tests/fixtures/` come from it.

```
MIT License

Copyright (c) 2026 Oddur Magnusson

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Plannotator

The AI code review (`crates/core/src/ai/review.rs` and its tests: review prompts, output contract, findings
validation and placement, the Markdown export) and the Guide's fence-diagram rule (`crates/core/src/ai/guide.rs`
`FENCE_DIAGRAMS`) are ported from Plannotator, dual-licensed under Apache 2.0 or MIT at
the user's option; Anvil uses it under MIT.

```
MIT License

Copyright (c) 2025 backnotprop

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Chase

The workbench (`packages/workbench`), the code index behind `code_search`, and AI completion's prompt building and
postprocessing are ported from Chase. Each ported file opens with a "Ported from Chase's …" header
(`docs/parity-chase.md`).

```
MIT License

Copyright (c) 2026 Pascal Seeber

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Factree

The OS sandbox for the agent sessions Anvil starts (`crates/server/src/local/cli_dirs.rs`, `sandbox`) follows
Factree's lanes at version 0.20.0 (commit e00aed9, `src/server/runtime/claude.ts`), the last version under the MIT
License. Later versions are under the Business Source License, and nothing is taken from them.

```
MIT License

Copyright (c) 2026 Factree contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Code - OSS (the workbench server)

The workbench's extension-host server is Code - OSS's remote server, built from Microsoft's source at the version
pinned in `packages/workbench/server.json` and bundled with the app. It is built in place of VSCodium's prebuilt server,
which has no release paired with a monaco-vscode-api version (docs/decisions.md, Workbench server); no VSCodium code
ships.

```
MIT License

Copyright (c) 2015 - present Microsoft Corporation

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Copilot Chat (the workbench's assistant)

The workbench carries Microsoft's Copilot Chat extension, built by `scripts/build-copilot.sh` from the MIT source in VS
Code's repository (`extensions/copilot`, at the commit pinned in `packages/workbench/server.json`) with Anvil's changes
(`packages/workbench/copilot/`), under the MIT License above (Copyright (c) Microsoft Corporation). GitHub's own packages
(`@vscode/copilot-api`, `@github/copilot*`) are not in it. The archive holds the full text of each licence, its own in
`LICENSE.txt` and these 277 npm packages' in `ThirdPartyNotices.txt`. The build prints this list and stops at a package
without a permissive licence:

- **MIT** (189): `@anthropic-ai/sdk@0.82.0`, `@azure/abort-controller@2.1.2`, `@azure/core-auth@1.10.1`,
  `@azure/core-auth@1.7.2`, `@azure/core-rest-pipeline@1.16.3`, `@azure/core-tracing@1.3.1`,
  `@azure/core-util@1.13.1`, `@azure/logger@1.3.0`, `@azure/opentelemetry-instrumentation-azure-sdk@1.0.0`,
  `@babel/runtime@7.27.1`, `@github/blackbird-external-ingest-utils@0.3.0`, `@hono/node-server@1.19.17`,
  `@js-sdsl/ordered-map@4.4.2`, `@microsoft/1ds-core-js@4.3.10`, `@microsoft/1ds-post-js@4.3.10`,
  `@microsoft/applicationinsights-channel-js@3.3.10`, `@microsoft/applicationinsights-common@3.3.10`,
  `@microsoft/applicationinsights-core-js@3.3.10`, `@microsoft/applicationinsights-shims@3.0.1`,
  `@microsoft/applicationinsights-web-basic@3.3.10`, `@microsoft/applicationinsights-web-snippet@1.0.1`,
  `@microsoft/dynamicproto-js@2.0.3`, `@microsoft/fast-element@1.14.0`, `@microsoft/fast-foundation@2.50.0`,
  `@microsoft/fast-react-wrapper@0.3.25`, `@microsoft/fast-web-utilities@5.4.1`, `@microsoft/tiktokenizer@1.0.10`,
  `@modelcontextprotocol/sdk@1.30.0`, `@nevware21/ts-async@0.5.4`, `@nevware21/ts-utils@0.14.0`,
  `@shikijs/core@1.15.2`, `@sinclair/typebox@0.34.41`, `@types/node@22.16.3`, `@typespec/ts-http-runtime@0.3.9`,
  `@vscode/copilot-typescript-server-plugin@1.0.0`, `@vscode/extension-telemetry@1.5.1`, `@vscode/l10n@0.0.18`,
  `@vscode/prompt-tsx@0.4.0-alpha.8`, `@vscode/tree-sitter-wasm@0.0.5-php.2`, `@vscode/webview-ui-toolkit@1.4.0`,
  `@xterm/headless@5.5.0`, `accepts@2.0.0`, `acorn-import-attributes@1.9.5`, `acorn@8.15.0`, `agent-base@7.1.3`,
  `ajv-formats@3.0.1`, `ajv@8.18.0`, `ansi-regex@5.0.1`, `ansi-styles@4.3.0`, `applicationinsights@2.9.8`,
  `async-hook-jl@1.7.6`, `balanced-match@4.0.3`, `base64-js@1.5.1`, `bignumber.js@9.3.1`, `body-parser@2.3.0`,
  `brace-expansion@5.0.12`, `bytes@3.1.2`, `call-bind-apply-helpers@1.0.2`, `call-bound@1.0.4`,
  `cjs-module-lexer@2.2.0`, `color-convert@2.0.1`, `color-name@1.1.4`, `content-disposition@1.0.1`,
  `content-type@1.0.5`, `content-type@2.0.0`, `cookie-signature@1.2.2`, `cookie@0.7.2`, `cors@2.8.6`,
  `cross-spawn@7.0.6`, `data-uri-to-buffer@4.0.1`, `debug@4.4.3`, `depd@2.0.0`, `diagnostic-channel-publishers@1.0.8`,
  `diagnostic-channel@1.1.1`, `dunder-proto@1.0.1`, `ee-first@1.1.1`, `emoji-regex@8.0.0`, `encodeurl@2.0.0`,
  `es-define-property@1.0.1`, `es-errors@1.3.0`, `es-object-atoms@1.1.1`, `escalade@3.1.1`, `escape-html@1.0.3`,
  `etag@1.8.1`, `eventsource-parser@3.0.6`, `eventsource@3.0.7`, `exenv-es6@1.1.1`, `express-rate-limit@8.5.1`,
  `express@5.2.1`, `extend@3.0.2`, `fast-deep-equal@3.1.3`, `fetch-blob@3.2.0`, `finalhandler@2.1.1`,
  `formdata-polyfill@4.0.10`, `forwarded@0.2.0`, `fresh@2.0.0`, `function-bind@1.1.2`, `get-intrinsic@1.3.0`,
  `get-proto@1.0.1`, `gopd@1.2.0`, `has-flag@4.0.0`, `has-symbols@1.1.0`, `hasown@2.0.4`, `hono@4.13.13`,
  `http-errors@2.0.1`, `http-proxy-agent@7.0.2`, `https-proxy-agent@7.0.6`, `iconv-lite@0.7.2`, `ignore@7.0.5`,
  `ip-address@10.7.2`, `ipaddr.js@1.9.1`, `is-fullwidth-code-point@3.0.0`, `is-promise@4.0.0`, `isbinaryfile@5.0.4`,
  `jose@6.1.3`, `json-bigint@1.0.0`, `json-schema-to-ts@3.1.1`, `json-schema-traverse@1.0.0`, `jsonc-parser@3.3.1`,
  `jwa@2.0.1`, `jws@4.0.1`, `linkify-it@5.0.2`, `lodash.camelcase@4.3.0`, `markdown-it@14.3.2`,
  `math-intrinsics@1.1.0`, `mdurl@2.0.0`, `media-typer@1.1.0`, `merge-descriptors@2.0.0`, `mime-db@1.54.0`,
  `mime-types@3.0.1`, `mime-types@3.0.2`, `module-details-from-path@1.0.4`, `ms@2.1.3`, `negotiator@1.0.0`,
  `node-domexception@1.0.0`, `node-fetch@3.3.2`, `object-assign@4.1.1`, `object-inspect@1.13.4`, `on-finished@2.4.1`,
  `parseurl@1.3.3`, `path-key@3.1.1`, `path-to-regexp@8.4.2`, `picomatch@4.0.4`, `pkce-challenge@5.0.1`,
  `proxy-addr@2.0.7`, `punycode.js@2.3.1`, `range-parser@1.2.1`, `raw-body@3.0.2`, `require-directory@2.1.1`,
  `require-from-string@2.0.2`, `require-in-the-middle@8.0.1`, `router@2.2.0`, `safe-buffer@5.1.2`,
  `safer-buffer@2.1.2`, `send@1.2.1`, `serve-static@2.2.1`, `shebang-command@2.0.0`, `shebang-regex@3.0.0`,
  `shiki@1.15.2`, `side-channel-list@1.0.1`, `side-channel-map@1.0.1`, `side-channel-weakmap@1.0.2`,
  `side-channel@1.1.1`, `stack-chain@1.3.7`, `statuses@2.0.2`, `string-width@4.2.3`, `strip-ansi@6.0.1`,
  `supports-color@7.2.0`, `tabbable@5.3.3`, `tas-client@0.4.6`, `toidentifier@1.0.1`, `ts-algebra@2.0.0`,
  `type-is@2.1.0`, `uc.micro@2.1.0`, `undici-types@6.21.0`, `undici@7.29.1`, `unpipe@1.0.0`, `vary@1.1.2`,
  `vscode-jsonrpc@8.2.0`, `vscode-languageserver-protocol@3.17.5`, `vscode-languageserver-textdocument@1.0.12`,
  `vscode-languageserver-types@3.17.5`, `vscode-tas-client@0.3.3`, `web-streams-polyfill@3.3.3`,
  `web-tree-sitter@0.23.2`, `wrap-ansi@7.0.0`, `ws@8.21.0`, `yargs@17.7.2`, `zod@3.25.76`.
- **Apache-2.0** (46): `@google/genai@1.30.0`, `@grpc/grpc-js@1.14.5`, `@grpc/proto-loader@0.8.0`,
  `@humanwhocodes/gitignore-to-minimatch@1.0.2`, `@opentelemetry/api-logs@0.211.0`, `@opentelemetry/api-logs@0.212.0`,
  `@opentelemetry/api-logs@0.219.0`, `@opentelemetry/api@1.9.0`, `@opentelemetry/context-async-hooks@2.8.0`,
  `@opentelemetry/core@1.30.1`, `@opentelemetry/core@2.5.1`, `@opentelemetry/core@2.8.0`,
  `@opentelemetry/exporter-logs-otlp-grpc@0.219.0`, `@opentelemetry/exporter-logs-otlp-http@0.219.0`,
  `@opentelemetry/exporter-logs-otlp-proto@0.219.0`, `@opentelemetry/exporter-metrics-otlp-grpc@0.219.0`,
  `@opentelemetry/exporter-metrics-otlp-http@0.219.0`, `@opentelemetry/exporter-metrics-otlp-proto@0.219.0`,
  `@opentelemetry/exporter-trace-otlp-grpc@0.219.0`, `@opentelemetry/exporter-trace-otlp-http@0.219.0`,
  `@opentelemetry/exporter-trace-otlp-proto@0.219.0`, `@opentelemetry/instrumentation@0.211.0`,
  `@opentelemetry/otlp-exporter-base@0.219.0`, `@opentelemetry/otlp-grpc-exporter-base@0.219.0`,
  `@opentelemetry/otlp-transformer@0.219.0`, `@opentelemetry/resources@1.30.1`, `@opentelemetry/resources@2.5.1`,
  `@opentelemetry/resources@2.8.0`, `@opentelemetry/sdk-logs@0.212.0`, `@opentelemetry/sdk-logs@0.219.0`,
  `@opentelemetry/sdk-metrics@2.8.0`, `@opentelemetry/sdk-trace-base@1.30.1`, `@opentelemetry/sdk-trace-base@2.8.0`,
  `@opentelemetry/sdk-trace-node@2.8.0`, `@opentelemetry/sdk-trace-web@2.8.0`,
  `@opentelemetry/semantic-conventions@1.28.0`, `@opentelemetry/semantic-conventions@1.39.0`, `detect-libc@2.1.2`,
  `ecdsa-sig-formatter@1.0.11`, `gaxios@7.3.0`, `gcp-metadata@8.1.2`, `google-auth-library@10.9.1`,
  `google-logging-utils@1.1.3`, `import-in-the-middle@2.0.6`, `long@5.3.2`, `typescript@7.1.0-dev.20261027.1`.
- **ISC** (15): `cliui@8.0.1`, `get-caller-file@2.0.5`, `inherits@2.0.4`, `isexe@2.0.0`, `lru-cache@11.1.0`,
  `once@1.4.0`, `semver@5.7.2`, `semver@7.7.4`, `setprototypeof@1.2.0`, `which@2.0.2`, `wrappy@1.0.2`, `y18n@5.0.8`,
  `yaml@2.8.3`, `yargs-parser@21.1.1`, `zod-to-json-schema@3.25.1`.
- **BSD-3-Clause** (14): `@protobufjs/aspromise@1.1.2`, `@protobufjs/base64@1.1.2`, `@protobufjs/codegen@2.0.5`,
  `@protobufjs/eventemitter@1.1.1`, `@protobufjs/fetch@1.1.1`, `@protobufjs/float@1.0.2`, `@protobufjs/path@1.1.2`,
  `@protobufjs/pool@1.1.0`, `@protobufjs/utf8@1.1.1`, `buffer-equal-constant-time@1.0.1`, `diff@8.0.3`,
  `fast-uri@3.1.8`, `protobufjs@7.6.5`, `qs@6.16.0`.
- **BSD-2-Clause** (8): `async-listener@0.6.10`, `best-effort-json-parser@1.2.1`, `cls-hooked@4.2.2`,
  `continuation-local-storage@3.2.1`, `emitter-listener@1.1.2`, `entities@4.5.0`, `json-schema-typed@8.0.2`,
  `shimmer@1.2.1`.
- **0BSD** (2): `tslib@1.14.1`, `tslib@2.8.1`.
- **BlueOak-1.0.0** (2): `minimatch@10.2.4`, `tar@7.5.21`.
- **Python-2.0** (1): `argparse@2.0.1`.

## metasearch2

The in-process web search ports its search engine recipes, HTML parsing, URL normalization, ranking and postsearch
enrichers from metasearch2 0.2.4 (https://github.com/mat-1/metasearch2) by mat-1, dedicated to the public domain under
CC0 1.0 Universal. Ported files: `src/engines/search/bing.rs`, `src/engines/search/rightdao.rs`,
`src/engines/postsearch/stackexchange.rs`, `src/engines/postsearch/docs_rs.rs`, `src/engines/postsearch/github.rs`,
`src/engines/postsearch/mdn.rs`, `src/parse.rs`, `src/engines/ranking.rs` and `src/urls.rs` (the request recipes and
postsearch enrichers in `crates/server/src/search/engines/`, the pure search domain in
`crates/core/src/search.rs`). No SearXNG or degoog code is included, and metasearch2's `src/engines/answer/`,
`src/engines/postsearch/minecraft_wiki.rs` and `src/web/` are not ported.

```
Creative Commons Legal Code

CC0 1.0 Universal

    CREATIVE COMMONS CORPORATION IS NOT A LAW FIRM AND DOES NOT PROVIDE
    LEGAL SERVICES. DISTRIBUTION OF THIS DOCUMENT DOES NOT CREATE AN
    ATTORNEY-CLIENT RELATIONSHIP. CREATIVE COMMONS PROVIDES THIS
    INFORMATION ON AN "AS-IS" BASIS. CREATIVE COMMONS MAKES NO WARRANTIES
    REGARDING THE USE OF THIS DOCUMENT OR THE INFORMATION OR WORKS
    PROVIDED HEREUNDER, AND DISCLAIMS LIABILITY FOR DAMAGES RESULTING FROM
    THE USE OF THIS DOCUMENT OR THE INFORMATION OR WORKS PROVIDED
    HEREUNDER.

Statement of Purpose

The laws of most jurisdictions throughout the world automatically confer
exclusive Copyright and Related Rights (defined below) upon the creator
and subsequent owner(s) (each and all, an "owner") of an original work of
authorship and/or a database (each, a "Work").

Certain owners wish to permanently relinquish those rights to a Work for
the purpose of contributing to a commons of creative, cultural and
scientific works ("Commons") that the public can reliably and without fear
of later claims of infringement build upon, modify, incorporate in other
works, reuse and redistribute as freely as possible in any form whatsoever
and for any purposes, including without limitation commercial purposes.
These owners may contribute to the Commons to promote the ideal of a free
culture and the further production of creative, cultural and scientific
works, or to gain reputation or greater distribution for their Work in
part through the use and efforts of others.

For these and/or other purposes and motivations, and without any
expectation of additional consideration or compensation, the person
associating CC0 with a Work (the "Affirmer"), to the extent that he or she
is an owner of Copyright and Related Rights in the Work, voluntarily
elects to apply CC0 to the Work and publicly distribute the Work under its
terms, with knowledge of his or her Copyright and Related Rights in the
Work and the meaning and intended legal effect of CC0 on those rights.

1. Copyright and Related Rights. A Work made available under CC0 may be
protected by copyright and related or neighboring rights ("Copyright and
Related Rights"). Copyright and Related Rights include, but are not
limited to, the following:

  i. the right to reproduce, adapt, distribute, perform, display,
     communicate, and translate a Work;
 ii. moral rights retained by the original author(s) and/or performer(s);
iii. publicity and privacy rights pertaining to a person's image or
     likeness depicted in a Work;
 iv. rights protecting against unfair competition in regards to a Work,
     subject to the limitations in paragraph 4(a), below;
  v. rights protecting the extraction, dissemination, use and reuse of data
     in a Work;
 vi. database rights (such as those arising under Directive 96/9/EC of the
     European Parliament and of the Council of 11 March 1996 on the legal
     protection of databases, and under any national implementation
     thereof, including any amended or successor version of such
     directive); and
vii. other similar, equivalent or corresponding rights throughout the
     world based on applicable law or treaty, and any national
     implementations thereof.

2. Waiver. To the greatest extent permitted by, but not in contravention
of, applicable law, Affirmer hereby overtly, fully, permanently,
irrevocably and unconditionally waives, abandons, and surrenders all of
Affirmer's Copyright and Related Rights and associated claims and causes
of action, whether now known or unknown (including existing as well as
future claims and causes of action), in the Work (i) in all territories
worldwide, (ii) for the maximum duration provided by applicable law or
treaty (including future time extensions), (iii) in any current or future
medium and for any number of copies, and (iv) for any purpose whatsoever,
including without limitation commercial, advertising or promotional
purposes (the "Waiver"). Affirmer makes the Waiver for the benefit of each
member of the public at large and to the detriment of Affirmer's heirs and
successors, fully intending that such Waiver shall not be subject to
revocation, rescission, cancellation, termination, or any other legal or
equitable action to disrupt the quiet enjoyment of the Work by the public
as contemplated by Affirmer's express Statement of Purpose.

3. Public License Fallback. Should any part of the Waiver for any reason
be judged legally invalid or ineffective under applicable law, then the
Waiver shall be preserved to the maximum extent permitted taking into
account Affirmer's express Statement of Purpose. In addition, to the
extent the Waiver is so judged Affirmer hereby grants to each affected
person a royalty-free, non transferable, non sublicensable, non exclusive,
irrevocable and unconditional license to exercise Affirmer's Copyright and
Related Rights in the Work (i) in all territories worldwide, (ii) for the
maximum duration provided by applicable law or treaty (including future
time extensions), (iii) in any current or future medium and for any number
of copies, and (iv) for any purpose whatsoever, including without
limitation commercial, advertising or promotional purposes (the
"License"). The License shall be deemed effective as of the date CC0 was
applied by Affirmer to the Work. Should any part of the License for any
reason be judged legally invalid or ineffective under applicable law, such
partial invalidity or ineffectiveness shall not invalidate the remainder
of the License, and in such case Affirmer hereby affirms that he or she
will not (i) exercise any of his or her remaining Copyright and Related
Rights in the Work or (ii) assert any associated claims and causes of
action with respect to the Work, in either case contrary to Affirmer's
express Statement of Purpose.

4. Limitations and Disclaimers.

 a. No trademark or patent rights held by Affirmer are waived, abandoned,
    surrendered, licensed or otherwise affected by this document.
 b. Affirmer offers the Work as-is and makes no representations or
    warranties of any kind concerning the Work, express, implied,
    statutory or otherwise, including without limitation warranties of
    title, merchantability, fitness for a particular purpose, non
    infringement, or the absence of latent or other defects, accuracy, or
    the present or absence of errors, whether or not discoverable, all to
    the greatest extent permissible under applicable law.
 c. Affirmer disclaims responsibility for clearing rights of other persons
    that may apply to the Work or any use thereof, including without
    limitation any person's Copyright and Related Rights in the Work.
    Further, Affirmer disclaims responsibility for obtaining any necessary
    consents, permissions or other rights required for any use of the
    Work.
 d. Affirmer understands and acknowledges that Creative Commons is not a
    party to this document and has no duty or obligation with respect to
    this CC0 or use of the Work.

```

## Bundled libraries under the Mozilla Public License 2.0

The UI bundles these unmodified npm packages (G8, diagrams). Their source is available from the npm registry at the
versions in `packages/web/package-lock.json`; the license text is at https://mozilla.org/MPL/2.0/.

- `@d2lang/d2` (MPL-2.0): draws ```d2 fences.
- `dompurify` (MPL-2.0 or Apache-2.0, used under Apache-2.0): sanitizes drawn diagrams.
