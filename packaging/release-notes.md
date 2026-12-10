<!-- Made by tools/release.sh from packaging/release-notes.md. Fill in every comment, check the
     Ukrainian with ukr-lint and ukr-ai-tells, then publish the draft. -->

Show Me {{VERSION}}: <!-- one line: what is new -->

Show Me {{VERSION}}: <!-- the same line in Ukrainian -->. Українською — нижче.

## Downloads · Завантаження

| File · Файл | For · Для | Notes · Примітки |
|---|---|---|
| [show-me-{{VERSION}}-x86_64.AppImage](https://github.com/mystiqpilot/show-me/releases/download/v{{VERSION}}/show-me-{{VERSION}}-x86_64.AppImage) | Linux, 64-bit Intel/AMD, glibc 2.31 or newer: one file, nothing to install<br>Linux, 64 біти Intel/AMD, glibc 2.31 або новіша: один файл, нічого не треба встановлювати | ffmpeg and ONNX Runtime (for object detection) are inside. Make it executable (`chmod +x`) and run it. AppImageUpdate or AppImageLauncher can update it.<br>ffmpeg і ONNX Runtime (для виявлення обʼєктів) уже всередині. Зробіть файл виконуваним (`chmod +x`) і запустіть. Оновити можна через AppImageUpdate або AppImageLauncher. |
| [show-me-{{VERSION}}-x86_64.AppImage.zsync](https://github.com/mystiqpilot/show-me/releases/download/v{{VERSION}}/show-me-{{VERSION}}-x86_64.AppImage.zsync) | AppImage update data<br>Дані для оновлення AppImage | Read by AppImageUpdate and AppImageLauncher; no need to download it.<br>Їх читають AppImageUpdate та AppImageLauncher, завантажувати вручну не треба. |
| [show-me-{{VERSION}}-linux-x86_64.tar.gz](https://github.com/mystiqpilot/show-me/releases/download/v{{VERSION}}/show-me-{{VERSION}}-linux-x86_64.tar.gz) | Linux, the program alone, to install by hand (glibc 2.31 or newer)<br>Linux, лише програма, щоб установити вручну (glibc 2.31 або новіша) | ONNX Runtime for object detection is next to the program. Install `ffmpeg` from your distribution to record and stream.<br>ONNX Runtime для виявлення обʼєктів лежить поруч із програмою. Для запису й трансляції встановіть `ffmpeg` зі свого дистрибутива. |
| [show-me-{{VERSION}}-windows-x86_64.zip](https://github.com/mystiqpilot/show-me/releases/download/v{{VERSION}}/show-me-{{VERSION}}-windows-x86_64.zip) | Windows 10 and 11, 64-bit: portable<br>Windows 10 і 11, 64 біти: портативна версія | Everything is inside: `ffmpeg.exe`, ONNX Runtime and the Visual C++ runtime it needs. Unpack the whole folder and start `show-me.exe`; nothing to install.<br>Усе вже всередині: `ffmpeg.exe`, ONNX Runtime і потрібне йому середовище Visual C++. Розпакуйте всю теку й запустіть `show-me.exe`, встановлювати нічого не треба. |
| [show-me-{{VERSION}}-windows-x86_64-winget.zip](https://github.com/mystiqpilot/show-me/releases/download/v{{VERSION}}/show-me-{{VERSION}}-windows-x86_64-winget.zip) | For winget, the Windows package manager<br>Для winget, менеджера пакетів Windows | No `ffmpeg.exe` and no Visual C++ runtime: winget installs both with the program. To download by hand, take the portable zip above.<br>Без `ffmpeg.exe` і без середовища Visual C++: winget встановлює їх разом із програмою. Щоб завантажити вручну, беріть портативний zip вище. |
| [show-me-{{VERSION}}-android.apk](https://github.com/mystiqpilot/show-me/releases/download/v{{VERSION}}/show-me-{{VERSION}}-android.apk) | Android 8.0 and newer, 64-bit ARM phones (also x86_64)<br>Android 8.0 і новіші, телефони з 64-бітним ARM (і x86_64) | ffmpeg and ONNX Runtime are included. The receiver goes on the phone's USB port (OTG).<br>ffmpeg і ONNX Runtime уже всередині. Приймач підʼєднують до USB-порту телефона (OTG). |
| [SHA256SUMS.txt](https://github.com/mystiqpilot/show-me/releases/download/v{{VERSION}}/SHA256SUMS.txt) | Checksums<br>Контрольні суми | |
| [THIRD-PARTY.md](https://github.com/mystiqpilot/show-me/releases/download/v{{VERSION}}/THIRD-PARTY.md) | The software Show Me is built from (also inside the archives)<br>Програми, з яких зібрано Show Me (є й в архівах) | |

## What is new

<!-- What is new since the last release, from the user's point of view. -->

## What has been tested

These release files themselves were tested, not only the sources:
<!-- What was tested from these files: Linux AppImage and archive, Windows zips, Android APK. -->

If you try it with real hardware, an issue with what you saw (device, system, what worked and what did not) is very welcome. To see the app without any hardware: `SHOWME_TEST_SOURCE=pattern ./show-me`.

## Known limits

<!-- Copy the previous release's list and update it. -->

## Licence

GPL-3.0-or-later. The Android APK, the Linux AppImage and the portable Windows zip contain ffmpeg programs built with x264 (and, on Android and in the AppImage, Mbed TLS). Their build scripts are in this repository at this tag (`android/ffmpeg/build.sh`, `tools/ffmpeg-linux.sh`, `tools/ffmpeg-windows.sh`); `THIRD-PARTY.md` names the exact source versions. The AppImage starts with the AppImage runtime (MIT; it contains libfuse, LGPL-2.1). The winget zip contains no ffmpeg. Object detection runs on Microsoft's ONNX Runtime 1.32.0 (MIT), which every file carries; the portable Windows zip also carries Microsoft's Visual C++ runtime DLLs, unchanged. The detection model is not included: it downloads from Hugging Face the first time detection is turned on. The menu icons are Phosphor Icons (MIT). Images are read with the `image` crate (MIT or Apache-2.0).

---

## Українською

### Що нового

<!-- Те саме, що в "What is new", українською. -->

### Що перевірено

Перевіряли самі файли випуску, а не лише вихідний код:
<!-- Те саме, що в "What has been tested", українською. -->

Якщо спробуєте зі справжнім обладнанням, напишіть issue про те, що побачили: пристрій, система, що спрацювало, а що ні. Подивитися застосунок без обладнання: `SHOWME_TEST_SOURCE=pattern ./show-me`.

### Відомі обмеження

<!-- Список з попереднього випуску, оновлений. -->

### Ліцензія

GPL-3.0-or-later. APK для Android, AppImage для Linux і портативний zip для Windows містять програми ffmpeg, зібрані з x264 (а на Android і в AppImage ще й з Mbed TLS). Скрипти, що їх збирають, лежать у цьому репозиторії на цьому тегу (`android/ffmpeg/build.sh`, `tools/ffmpeg-linux.sh`, `tools/ffmpeg-windows.sh`), а `THIRD-PARTY.md` називає точні версії вихідного коду. AppImage запускається через середовище виконання AppImage (MIT; у ньому є libfuse під LGPL-2.1). У zip для winget ffmpeg немає. Виявлення обʼєктів працює на ONNX Runtime 1.32.0 від Microsoft (MIT), який є в кожному файлі; портативний zip для Windows містить ще й незмінені DLL середовища Visual C++ від Microsoft. Моделі виявлення в архівах немає: вона завантажується з Hugging Face, коли виявлення вмикають уперше. Значки меню взято з Phosphor Icons (MIT). Зображення читає крейт `image` (MIT або Apache-2.0).
