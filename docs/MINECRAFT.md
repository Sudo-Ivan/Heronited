# Minecraft

Heronited runs Minecraft Java Edition instances like Prism, MultiMC and
FreesmLauncher do. Each instance is a folder under `<data dir>/minecraft/instances/<id>/`
with an `instance.json` and a `minecraft/` game folder. Instances show up in
the Collection as entries of `launchKind` `minecraft`, so playtime, sessions,
logs and the launch troubleshooter work as for any other game. Wine and Proton
are never used, and the Nexus mod overlay (see [MODS.md](MODS.md)) does not
apply.

Crate: `heronite-minecraft` (no GPUI, blocking functions). App: the Minecraft
page (Stores, "Game libraries"), `services::minecraft`, and the minecraft
prepare step in `heronite-launch`.

## Instances

- Pick a Minecraft version (releases, snapshots, old versions) and a loader:
  Vanilla, Fabric, Quilt, Forge or NeoForge.
- Libraries, assets, the client jar and natives are shared between instances
  and checked by hash. Downloads happen at the first launch, or earlier with
  "Download now".
- Per instance: Java, memory, JVM and game arguments, environment variables,
  a wrapper command, pre-launch and post-exit commands, window size, account.
- Groups, copy, rename, delete, export and import.

## Java

Heronited reads the Java the game needs from the version metadata. It uses an
installed Java that is new enough, or downloads Eclipse Temurin from Adoptium
(checksum verified) into `<data dir>/minecraft/java/`. A custom path can be set
per instance or in the defaults.

## Accounts

- **Offline**: a name, with the UUID Java derives for `OfflinePlayer:<name>`.
- **Microsoft**: device code sign-in. Heronited shows a code and opens the
  sign-in page, then runs the Xbox Live, XSTS and Minecraft services chain.
  Tokens are refreshed at launch. Accounts without the game can sign in but
  cannot launch online.
- **Ely.by and other authlib-injector servers**: username and password, with
  an optional two-factor code. Launch adds authlib-injector as a Java agent.

Tokens are sealed with the platform secret store (DPAPI on Windows, the
keyring-backed key on Linux). `accounts.json` holds only the sealed values.

The Microsoft client ID is the public one Prism and FreesmLauncher use. It is
not registered to Heronited. Set `HERONITED_MSA_CLIENT_ID` or the
`msaClientId` preference to use your own Azure application.

## Mods, resource packs and shaders

Each instance has Mods, Resource packs and Shaders tabs. Items can be switched
off (a `.disabled` suffix), removed, updated, or added from a file or by
dropping files on the tab. Mod metadata is read from the jar (Fabric, Quilt,
Forge, NeoForge and legacy `mcmod.info`).

Browse searches Modrinth and CurseForge, filtered by the instance's version
and loader, and installs required dependencies. Updates are found by file hash
(Modrinth) or fingerprint (CurseForge). Update checks cover mods only so far.

### CurseForge key

CurseForge needs an API key. Heronited ships none. Get one at
console.curseforge.com and paste it in the Browse tab, or set
`HERONITED_CURSEFORGE_KEY` at run time or build time. Files whose authors
block third-party downloads open their CurseForge page, and Heronited picks the
file up from the Downloads folder.

## Modpacks

Create instance has Modpack and Import modes.

- Modrinth (`.mrpack`), CurseForge (zip), Technic (platform and Solder packs)
  and Prism, MultiMC or Freesm instance zips.
- Paste a modrinth.com, curseforge.com or technicpack.net link, or a direct
  archive URL.
- Updating a pack replaces files the pack owns and keeps mods and edited
  configs the user added.
- An instance exports to `.mrpack`.
- Links: `modrinth://modpack/<slug>` and `curseforge://install?addonId=<id>&fileId=<id>`
  open the Minecraft page. Heronited registers them at start when no other
  program owns them.

## Worlds, servers and backups

- Worlds: name, mode, version, size, play directly, rename, copy, delete,
  export and import as zip, datapacks.
- Backups: local zips before launch or after exit (the last N are kept), and
  manual backups to the saves server. Automatic launch backups are local only.
- Servers: `servers.dat` editor with status ping (MOTD, players, version,
  latency) and Join. SRV records are not looked up yet.
- Screenshots, crash reports (with suspected mods) and logs, including `.gz`
  logs and a live view of `latest.log`.
- `options.txt` editor and JVM presets (G1GC, Aikar, generational ZGC, low
  memory), with a memory recommendation.
- Import instances from Prism, FreesmLauncher, MultiMC and PolyMC (copy).

## Tests

`cargo test -p heronite-minecraft` runs offline. Live tests need the network:
`cargo test -p heronite-minecraft --features manual-tests --test live`
(also `live_content`, `live_servers`). The CurseForge live test needs
`HERONITED_CURSEFORGE_KEY`. A full Microsoft sign-in has no automated test.
