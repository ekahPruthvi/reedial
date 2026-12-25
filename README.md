# reedial

`reedial` is a small tray app for Windows and Linux. It stays idle and uses almost no CPU or memory. Every day at **19:00** local time it builds and fills today's `masterlist.xlsx` in your Documents folder.

## What it does

1. Runs in the system tray. The status line shows one of these messages:
   - `reedial is suspended and is saving ur resource` (idle, waiting for 19:00)
   - `redial list is ready for today (Documents dir)` (masterlist is written)
   - `redial list failed (click to know more)` (a step failed; the detail line shows why)
2. At 19:00 (or when you click **Generate redial list now**) it does this:
   - Creates the folder `redial-doc` in your Documents folder if it is missing.
   - Reads today's `India Team lead list <date>.xlsx` and uses the sheet named with today's date.
   - If `masterlist.xlsx` does not exist, creates it from today's India sheet.
   - If `masterlist.xlsx` already exists, keeps all old rows and status values, and appends rows from today's India sheet. Columns are matched by header name. Rows whose phone number is already in the masterlist are skipped.
   - Adds two columns at the end if they are missing: `status name` and `status first date`.
   - Reads yesterday's `CDR <date>.xlsx` and fills `status name` and `status first date` (date part of `Call Start Time`) for rows where both status columns are empty. It copies the values from the CDR `Status Name` column. If `Status Name` is missing, it falls back to `Status`.
   - If a phone number is not in the CDR, the status cells stay blank. Rows that already have a status are never changed.
   - If a number appears more than once in the CDR, the earliest `Call Start Time` wins.
   - After the masterlist is saved, reads `redial logic.txt` and writes today's call list `callstoday-<DD-MM-YYYY>.xlsx` (see below).
3. The tray menu has these items:
   - Status and detail lines (read only)
   - **Generate redial list now**
   - **Check for updates**
   - **Quit**

The scheduler sleeps in steps of at most one hour, so the app does not poll. A suspend or timezone change does not move the 19:00 run.

## Data files

All data files live in `Documents/redial-doc/`. The folder name is set by `REDIAL_DOC_DIR` in `src/main.rs`.

| File | When it is used |
| --- | --- |
| `India Team lead list <date>.xlsx` | Today's date. Must contain a sheet whose name has today's date. |
| `CDR <date>.xlsx` | Yesterday's date. Must have a `Phone Number` column, a `Status Name` (or `Status`) column, and a `Call Start Time` column. |
| `masterlist.xlsx` | Created and updated by the app. The app reads its first sheet. |
| `redial logic.txt` | Read after the masterlist is done. Holds the calling rules per status name in `// Status name //` sections. |
| `callstoday-<DD-MM-YYYY>.xlsx` | Written by the app for today's date. Holds the rows that need a call today, with masterlist columns up to and including `Sale Date`. |

The call list uses `status first date` as day 0. For each row with a `status name` and a `status first date`, the day number is the number of days from `status first date` to today. The app looks up the status name section in `redial logic.txt` and keeps the row when that day has a call action (`Day N: ... Call ...`, `Every N days after Day X`, `Repeat Days ...`, and so on). Rows with no `status first date` or no `status name`, rows whose status is not in the file, and rules like `Discontinue Calling` or SMS-only days are left out. `(For N Days)` on an `Every ...` rule ends the repeat at day N. Attempt limits (`After N attempts`, `No calling after N attempts`) are checked by counting the scheduled call days from day 1 through today: after that many attempts the number is left out. `No calling after N attempts or M days` also stops calls after day M. `Outbound call resulting in ...` lines count as calls, because they are call attempts.

The number column in the masterlist uses the first header that matches `Phone Number`, `Number`, `Phone`, `Mobile`, or another name that contains `phone` or `number`. Phone numbers are compared by digits only.

Accepted date text in file and sheet names includes `DD-MM-YYYY`, `DD.MM.YYYY`, `DD/MM/YYYY`, `DD/MM/YY`, `M/D/YYYY`, `YYYY-MM-DD`, and similar forms.

## Autostart

On Windows, release builds add the app to `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` under the value name `org.scu.reedial` on every launch. Debug builds do not add it. To remove autostart, delete that registry value.

On Linux, there is no autostart entry. Add the binary to your desktop's autostart list if you want it to start at login, for example with a `.desktop` file in `~/.config/autostart/`.

## Build and run

Requirements:
- Rust toolchain (stable, edition 2024)
- Linux only: `pkg-config` and OpenSSL development files (`libssl-dev` on Debian/Ubuntu, `openssl` on Arch) for HTTPS, plus a running tray host that supports StatusNotifierItem (KDE, GNOME with an extension, XFCE panel plugin, and so on)
- Windows only: Visual Studio Build Tools with the MSVC toolchain

Commands:

```sh
cargo build --release
```

The binary is at `target/release/reedial` on Linux and `target\release\reedial.exe` on Windows.

## Windows installer

To make the Windows installer, install [Inno Setup 6](https://jrsoftware.org/isdl.php) and run:

```powershell
pwsh -File installer\build.ps1
```

The script builds the Windows release binary and runs `installer\reedial.iss`. The result is `installer\Output\reedial-setup.exe`.

The installer:
- Installs `reedial.exe` to `%LOCALAPPDATA%\Programs\reedial`. The folder is writable by the user, so **Check for updates** (self-update) can replace the binary.
- Adds Start Menu shortcuts for `reedial` and **Uninstall reedial**.
- Opens `reedial` after install.
- Adds the autostart entry `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\org.scu.reedial`, so the app starts at login.

To uninstall, open **Start Menu > reedial > Uninstall reedial**, or **Settings > Apps > Installed apps > reedial**. The uninstaller stops the running app, removes the files and shortcuts, and removes the autostart entry. Your data in `Documents\redial-doc` is not deleted.

Tag releases also include `reedial-setup.exe` next to the zip file. The installer asset name has no target triple, so `self_update` still picks the zip file for updates.

For development:

```sh
cargo build
./target/debug/reedial
```

## Releases and self-update

The app checks releases in this GitHub repository: `ekahPruthvi/reedial`.

The workflow in `.github/workflows/rust.yml` runs when you push a tag that starts with `v`. It builds two release files:

| Platform | Asset name |
| --- | --- |
| Linux x86_64 | `reedial-x86_64-unknown-linux-gnu.tar.gz` |
| Windows x86_64 | `reedial-x86_64-pc-windows-msvc.zip` |

Each asset holds the binary at its root (`reedial` or `reedial.exe`).

The update check picks the asset whose file name contains the target triple of the running binary (`env!("TARGET")`). An asset name must contain that full triple, or the app will not find a matching asset.

The workflow in `.github/workflows/windows-ci.yml` runs on every push and pull request. It builds the Windows release binary, makes the zip, and checks that `reedial.exe` is at the root of the zip and that the asset name has the target triple. These checks match what `self_update` needs.

To publish a new version:

1. Change `version` in `Cargo.toml`, for example from `0.1.0` to `0.2.0`.
2. Commit the change.
3. Create and push a tag with the same version, with a leading `v`: `git tag v0.2.0 && git push origin v0.2.0`.
4. Wait for the **Release reedial Binary** workflow to finish and check that the release has both assets.

Notes:
- The tag version must be higher than the version in `Cargo.toml` of the running app. Else the app reports `up to date`.
- After a successful update, the app restarts itself.
- The update replaces the running binary file in place. Put the binary in a folder the user can write to, for example a user folder. If the binary is in a protected folder, the update fails with a permission error shown in the tray.
- **Check for updates** needs internet access to `api.github.com` and `github.com`.

## Troubleshooting

- **Tray icon does not show on Linux:** make sure a tray host is running and the app runs in the same desktop session.
- **`redial list failed`:** open the tray menu and read the detail line. Common causes: the India file for today is missing, today's sheet name is missing, a required column is missing, the CDR file for yesterday is missing, `redial logic.txt` is missing, or `Sale Date` is missing from the masterlist.
- **Update says `up to date`:** the newest release tag is not higher than your app version, or no release exists yet.
- **Update fails with no matching asset:** the release asset name does not include your target triple, or the workflow failed for your platform.
