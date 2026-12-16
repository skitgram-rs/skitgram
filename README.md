# SkitGram

Неофициальный клиент Telegram для Windows x64 и Android ARM64. Интерфейс написан на Slint, логика на Rust, с Telegram работает TDLib. Проект в разработке.

## Запуск без аккаунта

Команды выполняются из корня проекта в PowerShell 7 на Windows. Установите стабильный Rust для MSVC (1.90 или новее), Visual Studio Build Tools с C++ и Windows SDK.

```powershell
cargo run --locked
```

Первый запуск скачает зависимости. Демо использует вымышленные чаты и хранит изменения в памяти. Ему не нужны ключи или TDLib.

## Сборка клиента

1. Получите собственные `API_ID` и `API_HASH` на [my.telegram.org](https://my.telegram.org/apps). Если файла `.secrets` ещё нет, скопируйте `.secrets.example` в `.secrets` и заполните оба поля без кавычек.
2. Выполните `./scripts/fetch-tdlib.ps1`. Скрипт проверяет SHA-256 архивов TDLib 1.8.61 и распаковывает библиотеки в `target/tdlib`.
3. Выберите платформу. Пути ниже предполагают стандартный `CARGO_TARGET_DIR`.

**Windows**

```powershell
./scripts/package-private.ps1 -PublicClient
./target/Public-windows/SkitGram.exe
```

Скрипт проверяет загрузку TDLib и открытие временной базы, создаёт ZIP и Portable EXE. Для запуска из папки оставьте DLL рядом с EXE.

**Android**

Установите JDK 21, Android SDK Platform 35, Build Tools 35.0.0 и NDK r28c. Задайте `JAVA_HOME`, `ANDROID_HOME` и `ANDROID_NDK_HOME`.

```powershell
rustup target add aarch64-linux-android
./android/build.ps1 -PublicClient
```

APK появится в `target/apk`. Для демо выполните `./android/build.ps1` без подготовки TDLib и ключей Telegram. Подпись создаётся локально в `%LOCALAPPDATA%\SkitGram`. Для обновлений сохраните исходный ключ и его файл `.p12.xml`, привязанный к профилю Windows.

**Не публикуйте сборки и кэш Cargo.** В режимах `public-client` и `private-client` реквизиты Telegram встраиваются в бинарные файлы и могут быть извлечены. Не добавляйте в Git ключи, сессии, базы, логи, снимки экрана и личные референсы.

## Проверки и работа с кодом

```powershell
cargo fmt --check
cargo test --locked --lib
cargo test --locked --lib --features public-client,history-lab
cargo run --locked --release --example history_bench --features public-client,history-lab -- 500 viewer
```

Первая группа тестов проверяет демо, навигацию и отрисовку. Вторая проверяет обработку обновлений, историю, медиа и API плагинов. `history-lab` подставляет пустые реквизиты. Используйте этот режим только для тестов и примеров.

Вместо `viewer` можно запустить `anchor`, `lists` или `updates`. Сценарий `drag` проверяет перемещение пальцем. Для него сначала задайте `$env:SKITGRAM_COMPACT='1'`. С тем же флагом сценарий `100 ime 32` сверяет положение последнего сообщения с краем виртуальной клавиатуры на 32 кадрах. Для серии замеров смотрите `python scripts/history_bench.py --help` (Python 3). Пример `telegram_preview` сохраняет тестовые снимки в каталог из переменной `SKITGRAM_PREVIEW`. Создайте его заранее за пределами проекта.

Для проверки прокрутки списка используйте `500 chat-scroll 100` вместо `500 viewer`. Сравнивайте число расчётов превью (`splits`) и время кадра на одном и том же компьютере с одинаковым профилем сборки. Это программная отрисовка на синтетических данных.

Для общего замера на телефоне запустите `python scripts/android_perf.py --seconds 45` (при необходимости укажите `--adb путь_к_adb`). Откройте SkitGram Public и повторите один и тот же маршрут через список чатов, диалог и вкладки. Скрипт собирает PSS, RSS и интервалы показа кадров только на переднем плане. Значение `null` означает отсутствие выборки. Интервалы от 250 мс считаются отдельно, так как включают простой. SurfaceFlinger хранит ограниченную историю, поэтому при медленном ADB возможны пропуски.

- Разметка находится в `ui/`, демо в `src/lib.rs` и `src/demo_data.rs`, клиент в `src/telegram/live.rs` и `src/telegram/live/`. Держите сетевые запросы и декодирование вне потока интерфейса.
- При изменениях истории проверяйте сохранение позиции при подгрузке и оба размера окна. Для сравнения доступен флаг `classic-history`.
- Перед обновлением Slint прочтите [описание Android-патча](vendor/slint-android/SKITGRAM.md). Сохраняйте лицензии в `vendor/`, `ui/fonts/` и `ui/emoji/`.
- Перед коммитом проверьте `git status --short`, `git diff --cached --stat` и `git diff --cached --check`. Для тестовых данных используйте только вымышленные примеры.
