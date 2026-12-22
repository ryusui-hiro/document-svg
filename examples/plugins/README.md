# Sample format plugin

`points-format/` is a docsvg format plugin: a folder with a manifest,
`.docsvg-plugin/plugin.json`, and the command the manifest names. It needs
a `docsvg` that loads plugins (a release binary, or a build with the
unstable `format-plugins` feature) and Python 3.

```sh
cargo build --features format-plugins --bin docsvg
printf '20 20\n100 80\n180 150\n' > /tmp/demo.points
target/debug/docsvg /tmp/demo.points --output /tmp/demo-out --plugin-dir examples/plugins/points-format
target/debug/docsvg formats points --plugin-dir examples/plugins
target/debug/docsvg plugins --plugin-dir examples/plugins
```

A plugin's command runs with your rights, without a sandbox. Load only
plugins you trust. The guide page "Format plugins"
(`docs/guide/en/format-plugins.md`) describes the manifest, the exchange
with the command, the settings file, the limits, and the managed policy
with which an administrator restricts plugins.
