#!/usr/bin/env bash
# Starts a simulated Android tablet without a window and waits until it is ready. Needs KVM and the Android SDK in $ANDROID_HOME.
set -euo pipefail
API="${API:-35}"
IMAGE="system-images;android-$API;google_apis;x86_64"
export PATH="$ANDROID_HOME/cmdline-tools/latest/bin:$ANDROID_HOME/platform-tools:$ANDROID_HOME/emulator:$PATH"
mkdir -p tablet-results
(yes || true) | sdkmanager --licenses >/dev/null
sdkmanager emulator platform-tools "$IMAGE" >/dev/null
echo no | avdmanager create avd --force --name vesper --package "$IMAGE" --device pixel_tablet
emulator -accel-check
nohup emulator -avd vesper -no-window -no-audio -no-boot-anim -no-snapshot -gpu swiftshader_indirect -memory 3072 -cores 4 >tablet-results/emulator.log 2>&1 &
timeout 600 adb wait-for-device
timeout 600 adb shell 'while [ "$(getprop sys.boot_completed)" != 1 ]; do sleep 1; done'
echo "ready after ${SECONDS}s: Android $(adb shell getprop ro.build.version.release), $(adb shell wm size), $(adb shell wm density)"
