# KernelSU Module WebUI Research

Research date: 2026-08-13

Scope: official KernelSU documentation/source and the official WebUI X repositories. This note records packaging, metadata, JavaScript bridge, and compatibility requirements for a KernelSU module WebUI.

## Required module layout

KernelSU recognizes a module WebUI when the installed module root contains the exact path `webroot/index.html`. `webroot` must be a direct child of the module root, and `index.html` is mandatory. CSS, JavaScript, images, and other WebUI assets also belong under `webroot`.

```text
module-root/
|-- module.prop
`-- webroot/
    `-- index.html
```

The install ZIP must therefore contain `module.prop` and `webroot/index.html` directly at ZIP root, without an extra wrapping directory. After installation, the corresponding device path should be `/data/adb/modules/<module-id>/webroot/index.html`.

KernelSU sets permissions and the SELinux context for `webroot` while installing the module. Its documentation explicitly advises module authors not to set permissions for this directory themselves unless they understand the consequences.

Sources:

- [KernelSU Module WebUI guide](https://kernelsu.org/guide/module-webui.html#webroot-directory)
- [KernelSU WebUI guide source](https://github.com/tiann/KernelSU/blob/main/website/docs/guide/module-webui.md#webroot-directory)

## `module.prop` requirements

`module.prop` is required for the module itself, but there is no separate WebUI enable flag. WebUI availability is determined by `webroot/index.html`.

Required metadata fields are `id`, `name`, `version`, `versionCode`, `author`, and `description`. `updateJson`, `actionIcon`, and `webuiIcon` are optional. `webuiIcon` only customizes the WebUI shortcut icon; omitting it does not disable or hide the WebUI.

Additional format constraints:

- `id` must match `^[a-zA-Z][a-zA-Z0-9._-]+$`.
- `versionCode` must be an integer.
- The file must use UNIX LF line endings, not CRLF.
- Icon paths are relative to the module root.

Sources:

- [KernelSU module guide: `module.prop`](https://kernelsu.org/guide/module.html#module-prop)
- [KernelSU module guide source](https://github.com/tiann/KernelSU/blob/main/website/docs/guide/module.md#moduleprop)

## Official JavaScript bridge

The official npm package is `kernelsu`. It is a build-time dependency: source code can import from it, but the resulting JavaScript and its dependencies must be bundled into files under `webroot`. A bare browser import does not imply that the WebView can fetch or resolve an npm package at runtime.

```javascript
import { exec, spawn } from 'kernelsu';
```

### `exec`

`exec(command, options?)` starts a root shell, executes a command, and returns a `Promise`. Await it and inspect `errno`, `stdout`, and `stderr`:

```javascript
const { errno, stdout, stderr } = await exec('getprop ro.product.model');
```

The short example on the WebUI guide historically omits `await`; the package API reference is explicit that `exec` returns a `Promise`, so implementation should use `await`.

Use `exec` for bounded operations such as reading status, applying a fixed mode, or saving a configuration. Supported options include `cwd` and `env`.

### `spawn`

`spawn(command, args?, options?)` starts a root process and returns a `ChildProcess`-like object. It exposes streamed `stdout`/`stderr` data and process events:

```javascript
const child = spawn('tail', ['-f', '/path/to/log']);
child.stdout.on('data', (data) => console.log(data));
child.stderr.on('data', (data) => console.error(data));
child.on('exit', (code) => console.log(code));
```

Use `spawn` only when streaming or long-running process control is needed. For this project's status/configuration UI, `await exec()` is the smaller and more compatible surface.

Sources:

- [KernelSU JavaScript API: `exec`](https://github.com/tiann/KernelSU/blob/main/js/README.md#exec)
- [KernelSU JavaScript API: `spawn`](https://github.com/tiann/KernelSU/blob/main/js/README.md#spawn)
- [KernelSU WebUI JavaScript guide](https://kernelsu.org/guide/module-webui.html#javascript-api)

## Compatibility caveats

The official KernelSU Manager natively hosts module WebUIs. WebUI X is an independent compatibility host for root-module WebUIs; it is not required to make the official KernelSU Manager show a WebUI.

Implementation should use the official KernelSU `kernelsu` bridge as its baseline. `exec` is the conservative choice for cross-host operation. Although `spawn` is an official KernelSU API, WebUI X has had host-specific `ksu.spawn` compatibility reports. If WebUI X support is important, periodic bounded `exec` calls are a safer fallback for log refresh than relying exclusively on a persistent `spawn` stream.

Magisk Manager does not natively implement KernelSU's module WebUI contract. A compatible external host such as WebUI X/MMRL is needed there. Consequently, successful display in KernelSU Manager does not prove identical behavior in every third-party host.

Sources:

- [WebUI X official repository](https://github.com/MMRLApp/WebUI-X-Portable)
- [WebUI X official documentation repository](https://github.com/MMRLApp/wx-docs)
- [WebUI X official JavaScript API repository](https://github.com/MMRLApp/WX-API)
- [WebUI X official issue tracker](https://github.com/MMRLApp/WebUI-X-Portable/issues)

## Security and persistence

Both `exec` and `spawn` run with root privileges. Do not interpolate arbitrary form values into shell strings. Prefer fixed actions and enumerated values, pass them to a module-owned script, and validate them again in that script. Avoid remote/CDN JavaScript because any script running in the WebUI can potentially reach the root bridge.

KernelSU documents that `localStorage` is removed when the Manager app is uninstalled. Persistent scheduler settings must therefore be written to the module's configuration/data path rather than stored only in the WebView.

Source:

- [KernelSU WebUI guide: tips](https://kernelsu.org/guide/module-webui.html#some-tips)

## Direct diagnosis for a missing WebUI entry

1. Inspect the ZIP and confirm its root directly contains `module.prop` and `webroot/index.html`.
2. Reinstall the module; adding files only to a local source tree does not change the already installed copy.
3. Verify `/data/adb/modules/<module-id>/webroot/index.html` exists on the device.
4. Verify `module.prop` is LF-terminated and has valid required fields.
5. Do not treat a missing `webuiIcon` as the cause; it is optional.
6. If the installed layout is correct but the entry is still absent, check and update the official KernelSU Manager before introducing WebUI X as a workaround.

