# Свои раннеры GitHub Actions

## Как это устроено

| Событие | Где выполняется |
| :--- | :--- |
| `pull_request` | только раннеры GitHub, без секретов |
| push в `main`, теги, `workflow_dispatch` | `home-win`, `home-linux` (WSL2), `home-mac`, если `SELF_HOSTED=true` |
| `x86_64-apple-darwin` в релизах | `home-mac` (кросс-компиляция); без `SELF_HOSTED` на `macos-15-intel` |
| `lint`, джобы с правом записи, `gate`, `validate`, `cla` | раннеры GitHub |

Пока переменная репозитория `SELF_HOSTED` не равна `true`, всё идёт на раннеры GitHub.
Это же аварийный выключатель, если домашние машины недоступны.

## Что здесь защищает машины

Репозиторий публичный. PR может переписать любой workflow и указать `runs-on: home-win`,
поэтому одного YAML недостаточно. Защита такая:

1. Запуск workflows из форков только после одобрения (настройки ниже).
2. Хук на каждой машине (`.github/runner/job-started.*`): пропускает только push и
   `workflow_dispatch` из `main` или тега этого репозитория, иначе убивает процесс джобы.
3. Отдельный пользователь без прав администратора на каждой машине.

Это не песочница. Кто может пушить в `main` или создавать теги, тот может выполнить код
на твоих машинах. Перед одобрением чужого PR читай изменения в `.github/`.

## 0. Настройки репозитория (до установки раннеров)

- [ ] Settings → Actions → General → **Approval for running fork pull request workflows**:
      `Require approval for all external contributors`.
- [ ] Там же → **Workflow permissions**: `Read repository contents and packages permissions`;
      снять `Allow GitHub Actions to create and approve pull requests`.
- [ ] Там же → **Actions permissions**: `Allow jumabek-dev, and select non-jumabek-dev, actions`;
      отметить `Allow actions created by GitHub`; в список:
      `Swatinem/rust-cache@*, dtolnay/rust-toolchain@*, contributor-assistant/github-action@*`.
- [ ] Там же: включить `Require actions to be pinned to a full-length commit SHA`
      (после мержа этих изменений).
- [ ] Settings → Rules → Rulesets, ветка `main`: только через PR; обязательные проверки
      `lint`, `test (ubuntu-latest)`, `test (windows-latest)`, `test (macos-latest)`;
      запрет force push. Ветку `cla-signatures` в правило не включать.
- [ ] Ruleset для тегов `v*` и `skill-*`: создавать, менять и удалять можно только мейнтейнерам.
- [ ] Settings → Collaborators and teams: право записи только тем, кому доверяешь свои машины.
- [ ] Если в репозитории нет кнопки `New self-hosted runner`: настройки организации →
      Actions → General, разрешить раннеры уровня репозитория для `jumabek`.
      Раннеры регистрируй на репозиторий, а не на организацию.

## Токены регистрации

Settings → Actions → Runners → **New self-hosted runner**. На странице есть актуальные команды
скачивания с проверкой контрольной суммы и токен (живёт один час, для каждой машины бери новый).
В команды `config` ниже токен не подставлен: скрипт спросит его сам. Не сохраняй его в файлы.

## 1. Windows: `home-win`

Всё в PowerShell от администратора.

1. Инструменты:

   ```powershell
   winget install --id Git.Git -e --scope machine
   winget install --id Microsoft.PowerShell -e
   winget install --id 7zip.7zip -e
   winget install --id Python.Python.3.12 -e --scope machine
   winget install --id Microsoft.VisualStudio.2022.BuildTools -e --override "--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
   Set-ExecutionPolicy RemoteSigned -Scope LocalMachine
   ```

   Node 22 поставь MSI-установщиком с nodejs.org.

2. `PATH` системы. Git должен стоять раньше `System32`, иначе `bash` окажется из WSL:

   ```powershell
   $path = [Environment]::GetEnvironmentVariable("Path", "Machine")
   [Environment]::SetEnvironmentVariable("Path", "C:\Program Files\Git\bin;$path;C:\Program Files\7-Zip", "Machine")
   $py = "C:\Program Files\Python312"
   Copy-Item "$py\python.exe" "$py\python3.exe"   # иначе python3 может найти заглушку Microsoft Store
   ```

3. Пользователь без прав администратора (пароль придумай и введи сам):

   ```powershell
   New-LocalUser -Name gha-runner -Password (Read-Host "Пароль" -AsSecureString) -PasswordNeverExpires
   Add-LocalGroupMember -SID S-1-5-32-545 -Member gha-runner
   ```

4. Хук. Из клона `main`, доступный раннеру только на чтение:

   ```powershell
   New-Item -ItemType Directory C:\gha-hooks
   Copy-Item .github\runner\job-started.ps1 C:\gha-hooks\
   icacls C:\gha-hooks /inheritance:r /grant "*S-1-5-32-544:(OI)(CI)F" "*S-1-5-18:(OI)(CI)F" "gha-runner:(OI)(CI)RX"
   ```

5. Раннер: создай `C:\actions-runner`, скачай и распакуй туда архив командами со страницы GitHub, затем:

   ```powershell
   cd C:\actions-runner
   Add-Content .env "ACTIONS_RUNNER_HOOK_JOB_STARTED=C:\gha-hooks\job-started.ps1"
   .\config.cmd --url https://github.com/jumabek-dev/jumabek --labels home-win
   ```

   На вопрос про службу ответь `Y`, учётная запись `.\gha-runner`, затем пароль.

6. Проверка: `Get-Service actions.runner.*` показывает `Running`.

## 2. WSL2: `home-linux`

Нужен отдельный дистрибутив: в рабочем есть доступ к дискам Windows.

1. В PowerShell (под своим пользователем):

   ```powershell
   wsl --update
   wsl --install -d Ubuntu-24.04 --name gha-runner
   ```

2. Внутри дистрибутива отрежь доступ к Windows:

   ```bash
   sudo tee /etc/wsl.conf > /dev/null <<'CONF'
   [boot]
   systemd=true
   [automount]
   enabled=false
   mountFsTab=false
   [interop]
   enabled=false
   appendWindowsPath=false
   CONF
   ```

   Затем в PowerShell `wsl --terminate gha-runner` и `wsl -d gha-runner`.

3. Инструменты:

   ```bash
   sudo apt update
   sudo apt install -y build-essential pkg-config git curl jq xz-utils zip unzip python3 python3-venv

   cd /tmp
   curl -fsSLO https://nodejs.org/dist/latest-v22.x/SHASUMS256.txt
   F=$(awk '/linux-x64.tar.xz/{print $2}' SHASUMS256.txt)
   curl -fsSLO "https://nodejs.org/dist/latest-v22.x/$F"
   sha256sum -c --ignore-missing SHASUMS256.txt && sudo tar -xJf "$F" -C /usr/local --strip-components=1

   # системные библиотеки Chromium для проверки сайта
   python3 -m venv /tmp/pw && /tmp/pw/bin/pip install playwright && sudo /tmp/pw/bin/playwright install-deps chromium
   ```

4. Пользователь и хук:

   ```bash
   sudo useradd -m -s /bin/bash gha-runner
   git clone --depth 1 https://github.com/jumabek-dev/jumabek /tmp/jumabek
   sudo install -D -o root -g root -m 755 /tmp/jumabek/.github/runner/job-started.sh /opt/gha-hooks/job-started.sh
   ```

5. Раннер:

   ```bash
   sudo -iu gha-runner
   mkdir actions-runner && cd actions-runner
   # скачай и распакуй архив Linux x64 командами со страницы GitHub
   echo "ACTIONS_RUNNER_HOOK_JOB_STARTED=/opt/gha-hooks/job-started.sh" >> .env
   ./config.sh --url https://github.com/jumabek-dev/jumabek --labels home-linux
   exit

   cd /home/gha-runner/actions-runner
   sudo ./bin/installdependencies.sh
   sudo ./svc.sh install gha-runner
   sudo ./svc.sh start
   ```

6. WSL выключает дистрибутив без открытых сессий. Чтобы он поднимался при входе в Windows:

   ```powershell
   schtasks /Create /TN gha-wsl /SC ONLOGON /TR "conhost.exe --headless wsl.exe -d gha-runner --exec /usr/bin/sleep infinity"
   schtasks /Run /TN gha-wsl
   ```

Дистрибутивы WSL2 делят одну виртуальную машину и сеть, это изоляция слабее отдельного компьютера.

## 3. MacBook Neo: `home-mac`

1. Под своим пользователем:

   ```bash
   xcode-select --install
   brew install git python@3.12 node@22
   sudo sysadminctl -addUser gha-runner -fullName "GHA Runner" -password -
   ```

2. Хук (из клона `main`):

   ```bash
   sudo mkdir -p /opt/gha-hooks
   sudo install -o root -g wheel -m 755 .github/runner/job-started.sh /opt/gha-hooks/job-started.sh
   ```

3. Раннер. `PATH` задаётся до `config.sh`: он сохраняется в файл `.path`.

   ```bash
   sudo -iu gha-runner
   export PATH="/opt/homebrew/opt/python@3.12/libexec/bin:/opt/homebrew/opt/node@22/bin:/opt/homebrew/bin:$PATH"
   mkdir actions-runner && cd actions-runner
   # скачай и распакуй архив macOS ARM64 командами со страницы GitHub
   echo "ACTIONS_RUNNER_HOOK_JOB_STARTED=/opt/gha-hooks/job-started.sh" >> .env
   echo "CARGO_BUILD_JOBS=4" >> .env   # 8 GB памяти
   ./config.sh --url https://github.com/jumabek-dev/jumabek --labels home-mac
   cp bin/runsvc.sh . && chmod 755 runsvc.sh
   mkdir -p ~/Library/Logs
   exit
   ```

4. Служба. `svc.sh` на macOS работает только при входе пользователя в систему, поэтому LaunchDaemon:

   ```bash
   sudo tee /Library/LaunchDaemons/dev.jumabek.runner.plist > /dev/null <<'PLIST'
   <?xml version="1.0" encoding="UTF-8"?>
   <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
   <plist version="1.0"><dict>
     <key>Label</key><string>dev.jumabek.runner</string>
     <key>UserName</key><string>gha-runner</string>
     <key>WorkingDirectory</key><string>/Users/gha-runner/actions-runner</string>
     <key>ProgramArguments</key><array><string>/Users/gha-runner/actions-runner/runsvc.sh</string></array>
     <key>EnvironmentVariables</key><dict><key>HOME</key><string>/Users/gha-runner</string></dict>
     <key>RunAtLoad</key><true/>
     <key>KeepAlive</key><true/>
     <key>StandardOutPath</key><string>/Users/gha-runner/Library/Logs/runner.log</string>
     <key>StandardErrorPath</key><string>/Users/gha-runner/Library/Logs/runner.log</string>
   </dict></plist>
   PLIST
   sudo launchctl bootstrap system /Library/LaunchDaemons/dev.jumabek.runner.plist
   sudo pmset -c sleep 0   # не засыпать от зарядки; крышку держи открытой
   ```

## 4. Проверь защиту, потом включай

Все три раннера в Settings → Actions → Runners должны быть `Idle`. Затем запушь временную
ветку `guard-check` с файлом `.github/workflows/guard-check.yml`:

```yaml
name: guard-check
on:
  push:
    branches: [guard-check]
permissions: {}
jobs:
  refused:
    strategy:
      fail-fast: false
      matrix:
        label: [home-win, home-linux, home-mac]
    runs-on: [self-hosted, "${{ matrix.label }}"]
    timeout-minutes: 5
    steps:
      - run: echo THE GUARD IS NOT WORKING
      - if: always()
        run: echo THE GUARD IS NOT WORKING
```

Все три джобы должны упасть, строки `THE GUARD IS NOT WORKING` не должно быть ни в одном логе,
раннеры после этого снова `Idle`. Удали ветку. Если что-то выполнилось, не включай
`SELF_HOSTED` и останови службы.

Если всё верно: Settings → Secrets and variables → Actions → **Variables** →
`SELF_HOSTED` = `true`.

## Обслуживание

- `target/` на домашних машинах не чистится между запусками CI. Если кончается место,
  удали `_work/jumabek/jumabek/target` в папке раннера.
- Выключенная машина: её джобы ждут в очереди (до суток), а релиз ждёт CI не дольше 90 минут.
- После изменения хука в репозитории скопируй новую версию на машины вручную.
