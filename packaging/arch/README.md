# Arch Linux packaging for GitTree

Ogni release pubblica già un pacchetto per Arch Linux, `GitTree-<ver>-linux-x64.pacman`,
che si installa con `sudo pacman -U`. È anche quello che scarica l'aggiornamento
integrato nel programma.

Questo PKGBUILD (`gittree-bin`) prepara gli stessi file con `makepkg`,
partendo dal `.deb` ufficiale `GitTree-<ver>-linux-amd64.deb`: programma in
`/opt/GitTree`, `gittree.desktop` e icone hicolor. Rispetto al `.deb` cambia solo
`resources/package-type`, che dice all'aggiornamento di usare `pacman`, e manca il
changelog Debian.

Manca anche lo script d'installazione del pacchetto ufficiale: GitTree si avvia dal
menu o con `/opt/GitTree/gittree`, senza il comando `gittree` in `/usr/bin`.

## Build e installazione

```bash
cd packaging/arch
makepkg -si          # build + pacman -U
```

oppure, solo build:

```bash
makepkg -f
```

Un servizio `org.freedesktop.secrets` (per esempio `gnome-keyring` o KWallet) è
facoltativo: senza, GitTree dimentica gli account alla chiusura.

## Disinstallazione

```bash
sudo pacman -R gittree-bin
```

I dati utente restano in `~/.config/gittree` (non vengono toccati).

## Aggiornamento a una nuova release

1. Leggere la release su `https://github.com/giannoccarol/gittree/releases`
   (o `gh release view v<ver>`).
2. Aggiornare in `PKGBUILD`:
   - `pkgver=<ver>` e `pkgrel=1`
   - `sha256sums` con lo sha256 di `GitTree-<ver>-linux-amd64.deb`
   - `depends`, se è cambiata la sezione `pacman` di `packaging/electron-builder.yml`
3. Rigenerare `.SRCINFO`:
   ```bash
   makepkg --printsrcinfo > .SRCINFO
   ```
4. Costruire con `makepkg -f` e confrontare i file con quelli del `.pacman` ufficiale.

## Pubblicazione AUR (opzionale)

Per pubblicare su AUR basta clonare il repository AUR `gittree-bin`,
copiare `PKGBUILD` + `.SRCINFO` e fare `git push` sul repo AUR.
