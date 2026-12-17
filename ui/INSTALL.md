# Установка и запуск Spatial Visualizer

Пошаговая инструкция для Linux. Описаны три режима работы визуализатора:

| Режим | Что нужно | Когда использовать |
| --- | --- | --- |
| **USB HID (direct)** | только Qt 6 + права на `/dev/hidraw*` | нужно смотреть живое устройство без демона и QtGrpc |
| **Daemon (gRPC)** | QtGrpc/Protobuf + Rust-демон | штатная архитектура ветки `host-integration` |
| **Demo (simulator)** | только Qt 6 | проверка интерфейса без железа |

Прямой HID-режим не требует `hidapi`, QtGrpc, Protobuf или запущенного
демона.

---

## 1. Требования

- Linux (интерфейс `hidraw`).
- Компилятор с поддержкой C++23 (GCC 13+ или Clang 16+).
- CMake ≥ 3.21.
- Ninja.
- Qt 6: Core, Gui, Widgets, Test. Проверено на Qt 6.4.2.
- Для режима **Daemon**: Rust-тулчейн и модули Qt Grpc/Protobuf/Network.
- Для режима **USB HID**: физический контроллер Spatial (VID `0xC0DE`,
  PID `0xCAFE`) и udev-правило из этого репозитория.

### Ubuntu / Debian

```sh
sudo apt update
sudo apt install build-essential cmake ninja-build qt6-base-dev
```

Пакет `qt6-base-dev` содержит Qt6 Core/Gui/Widgets/Test. Отдельный `hidapi`
не нужен.

### Arch Linux

```sh
sudo pacman -S base-devel cmake ninja qt6-base
```

### Fedora

```sh
sudo dnf install gcc-c++ cmake ninja-build qt6-qtbase-devel
```

### Проверка версий

```sh
cmake --version
ninja --version
qmake6 -query QT_VERSION
```

---

## 2. Сборка

Все команды выполняются из корня репозитория `spatial-controller`.

```sh
cmake -S ui -B ui/build -G Ninja -DCMAKE_BUILD_TYPE=Release
cmake --build ui/build
```

Для отладки замените `Release` на `Debug`.

Если Qt Grpc/Protobuf не установлены, CMake выведет:

```text
Qt Grpc/Protobuf not found: building the visualizer without the gRPC daemon transport
```

Это нормально: режимы **USB HID** и **Demo** соберутся и будут работать.

Готовый бинарник:

```text
ui/build/spatial-ui
```

Пересборка после изменений:

```sh
cmake --build ui/build
```

---

## 3. Доступ к USB-устройству

По умолчанию `/dev/hidraw*` принадлежит `root`, поэтому обычный пользователь
не может открыть устройство. Установите udev-правило один раз.

```sh
sudo install -m 0644 ui/udev/60-spatial-controller.rules \
    /etc/udev/rules.d/60-spatial-controller.rules

sudo udevadm control --reload-rules
sudo udevadm trigger --subsystem-match=hidraw
```

После этого **отключите и снова подключите контроллер** — правило применяется
в момент создания устройства.

Проверка:

```sh
lsusb | grep -i 'c0de:cafe'
ls -l /dev/hidraw*
id -nG
```

Правило выдаёт доступ активному пользователю графической сессии
(`TAG+="uaccess"`) и группе `plugdev`. Если группа `plugdev` используется в
вашей системе, добавьте себя в неё:

```sh
sudo usermod -aG plugdev "$USER"
```

После изменения групп нужно выйти из сессии и войти снова.

Не рекомендуется запускать визуализатор через `sudo` и не стоит делать
`chmod 777 /dev/hidraw*` — используйте udev-правило.

Удалить правило:

```sh
sudo rm /etc/udev/rules.d/60-spatial-controller.rules
sudo udevadm control --reload-rules
```

---

## 4. Запуск

### 4.1. Прямой USB HID (основной режим на этой машине)

```sh
./ui/build/spatial-ui --hid
```

Или через Makefile:

```sh
make ui-hid
```

Что происходит:

1. Приложение ищет `/dev/hidraw*` с VID/PID `0xC0DE:0xCAFE`.
2. Проверяет HID-дескриптор (Generic Desktop / Multi-Axis Controller).
3. Подключается и читает отчёты:
   - ID 1 — позиция `x, y, z`;
   - ID 2 — ориентация `rx, ry, rz`;
   - ID 3 — битовое поле кнопок.
4. Обновляет интерфейс с частотой ~60 Гц.
5. Если устройство не найдено, повторяет поиск каждую секунду — можно
   подключить контроллер уже после запуска.

В интерфейсе также можно выбрать **USB HID (direct)** в списке **Source** и
нажать **Connect**. На сборках без QtGrpc этот режим выбран по умолчанию.

### 4.2. Симулятор (без устройства)

```sh
./ui/build/spatial-ui --demo
```

Или выберите **Demo (simulator)** в списке **Source**.

### 4.3. Через демон (gRPC)

Требуется сборка Qt с модулями Grpc/Protobuf/Network. Если CMake написал
`without the gRPC daemon transport`, этот режим в текущей сборке недоступен.

Терминал 1 — демон:

```sh
cargo build -p client --bin spatial-daemon
cargo run -p client --bin spatial-daemon -- spatial-daemon
```

Терминал 2 — визуализатор:

```sh
./ui/build/spatial-ui --socket spatial-daemon
```

Либо:

```sh
make daemon-run   # терминал 1
make ui-run       # терминал 2
```

Важно: демон и прямой HID-режим могут читать устройство одновременно —
`hidraw` допускает нескольких читателей.

### 4.4. Полезные параметры

```sh
./ui/build/spatial-ui --help
./ui/build/spatial-ui --socket my-daemon
./ui/build/spatial-ui --demo --screenshot shot.png
```

`--screenshot <file>` сохраняет снимок окна и завершает приложение.

Переменная окружения `SPATIAL_DAEMON_SOCKET` задаёт имя абстрактного сокета,
если `--socket` не указан.

---

## 5. Работа с интерфейсом

1. Выберите источник в списке **Source**.
2. Нажмите **Connect**.
3. Индикатор в карточке **CONNECTION** должен стать **LIVE**.
4. Для смены источника сначала нажмите **Disconnect** — во время соединения
   список источников заблокирован.

Что показывают карточки:

- **POSITION** — нормализованные X/Y/Z, полная шкала 32767.
- **ORIENTATION** — RX/RY/RZ в приблизительных градусах (±180°).
- **TELEMETRY** — кнопки (только прямой HID), частота отчётов, число
  сэмплов, возраст последнего отчёта, время сессии.
- **Logs** — журнал: события транспорта и изменения кнопок в HID-режиме,
  либо `WatchLogs` демона.

Кнопка **Logs** в тулбаре открывает панель журнала.

---

## 6. Тесты

```sh
ctest --test-dir ui/build --output-on-failure
```

Ожидаемый результат:

```text
1/2 Test #1: simulated_source ... Passed
2/2 Test #2: hid_report ....... Passed
```

Тест `hid_report` проверяет разбор отчётов без физического устройства:
порядок байтов, отрицательные значения, кнопки и обрезанные пакеты.

Полный набор тестов проекта (Rust + Python + Qt):

```sh
make test
```

---

## 7. Диагностика

### Устройство не найдено

Сообщение:

```text
Spatial controller not found (VID 0xC0DE, PID 0xCAFE)
```

Проверьте:

```sh
lsusb | grep -i 'c0de:cafe'
ls /dev/hidraw*
dmesg -T | tail -40
```

Если `lsusb` видит устройство, но `/dev/hidraw*` нет — проверьте кабель,
порт и сообщения ядра. Если узлы есть, но приложение их не выбирает — возможно,
прошивка использует другой дескриптор; посмотрите журнал приложения.

### Нет прав на /dev/hidraw*

Сообщение:

```text
No permission for /dev/hidraw* — install ui/udev/60-spatial-controller.rules and replug the device
```

Установите udev-правило из раздела 3 и **переподключите** устройство.
Проверьте ACL:

```sh
getfacl /dev/hidraw0
```

Не запускайте приложение через `sudo`.

### Qt Grpc not available

Это ожидаемо для системной Qt 6.4.2 без модулей Grpc/Protobuf. Используйте
`--hid` или `--demo`. Для режима демона нужна Qt-сборка с Grpc/Protobuf,
после чего CMake нужно переконфигурировать.

### Нет данных, хотя статус LIVE

- Откройте **Logs** и проверьте, есть ли строка `USB HID ready`.
- Проверьте частоту отчётов в **TELEMETRY**: в HID-режиме около 60 Гц.
- Убедитесь, что прошивка отправляет отчёты ID 1–3.
- Для режима демона проверьте, что запущен `spatial-daemon` с тем же именем
  сокета.

### Список Source заблокирован

Нажмите **Disconnect**. Смена источника во время активного соединения
запрещена, чтобы не терять поток данных неожиданно.

---

## 8. Ограничения

- Прямой HID-режим не читает логи прошивки (defmt/RTT) — только события
  транспорта и кнопки.
- `daemon.proto` пока не экспортирует поле кнопок, поэтому в режиме демона
  поле **Buttons** остаётся пустым. Отказы датчиков уже доступны через
  `WatchFaults`/`ActiveFaults`, но интерфейс их пока не отображает.
- RPC калибровки и профилей уже есть в `daemon.proto`, но элементов управления
  калибровкой в интерфейсе пока нет.
- Прямой HID-режим рассчитан на Linux; на других платформах источник
  компилируется в заглушку с сообщением об ошибке.
