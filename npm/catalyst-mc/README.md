# Catalyst

Create, run and manage Minecraft servers from your terminal. It works over SSH on headless Linux servers, on macOS, and on Windows.

```shell
npm install -g catalyst-mc
catalyst
```

Press `?` inside the app for the key reference. Pass `--data-dir <folder>` to keep servers somewhere other than the default data folder (`~/.config/catalyst` on Linux).

Catalyst downloads the right Java for each Minecraft version. Paper, Purpur, Fabric and Vanilla are supported, with a live console, server.properties, whitelist and bans, a file editor, backups, Modrinth plugins and mods, analytics and ngrok sharing.

Quitting, closing the SSH session or sending SIGTERM stops running servers after saving their worlds. Run it inside `tmux` or `screen` to keep servers running after you disconnect.

Source and the Windows desktop app: https://github.com/leifiyoo/catalyst
