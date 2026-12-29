#!/usr/bin/env bash
# Starts a simulated Android tablet without a window and waits until it is ready. Needs KVM and the Android SDK in $ANDROID_HOME.
set -euo pipefail
API="${API:-35}"
IMAGE="system-images;android-$API;default;x86_64"   # the one with Google apps has an account, and Android then refuses a device owner
export PATH="$ANDROID_HOME/cmdline-tools/latest/bin:$ANDROID_HOME/platform-tools:$ANDROID_HOME/emulator:$PATH"
export ANDROID_AVD_HOME="$HOME/.android/avd"   # the two tools below disagree about the default
mkdir -p tablet-results "$ANDROID_AVD_HOME"
yes 2>/dev/null | sdkmanager --licenses >/dev/null || true
sdkmanager emulator platform-tools "$IMAGE" >/dev/null
echo no | avdmanager create avd --force --name vesper --package "$IMAGE" --device pixel_tablet
echo hw.keyboard=yes >>"$ANDROID_AVD_HOME/vesper.avd/config.ini"   # a real keyboard, so the one on the screen doesn't cover the buttons
emulator -accel-check
nohup emulator -avd vesper -no-window -no-audio -no-boot-anim -no-snapshot -gpu swiftshader_indirect -memory 3072 -cores 4 >tablet-results/emulator.log 2>&1 &
timeout 120 adb wait-for-device || { tail -20 tablet-results/emulator.log; exit 1; }
timeout 480 adb shell 'while [ "$(getprop sys.boot_completed)" != 1 ]; do sleep 1; done'
adb shell settings put secure show_ime_with_hard_keyboard 0
echo "ready after ${SECONDS}s: Android $(adb shell getprop ro.build.version.release), $(adb shell wm size), $(adb shell wm density)"
