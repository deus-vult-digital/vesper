#!/usr/bin/env bash
# A first look at what the simulated tablet allows.
set -uo pipefail
export PATH="$ANDROID_HOME/platform-tools:$PATH"
OUT=tablet-results; mkdir -p "$OUT"; P=dev.deusvult.vesper
shot() { adb exec-out screencap -p >"$OUT/$1.png"; }
fail=0; check() { if eval "$2"; then echo "PASS $1"; else echo "FAIL $1"; fail=1; fi; }
adb install -r android/app/build/outputs/apk/debug/app-debug.apk
adb shell pm list packages | sort >"$OUT/packages.txt"; adb shell dumpsys account | head -5
adb shell dpm set-device-owner $P/.dpc.VesperAdminReceiver | tee "$OUT/owner.txt"
check "Vesper controls the tablet" 'grep -q Success "$OUT/owner.txt"'
adb shell am start -W -n $P/.ui.MainActivity; sleep 15; shot 1-open
adb shell dumpsys device_policy >"$OUT/policy.txt"
check "factory reset is off" 'grep -q no_factory_reset "$OUT/policy.txt"'
check "Vesper can hold the screen" 'grep -A3 -i lockTaskPackages "$OUT/policy.txt" | grep -q $P'
adb uninstall $P 2>&1 | tee "$OUT/uninstall.txt"
check "Vesper can not be removed" '! grep -q Success "$OUT/uninstall.txt"'
check "usage access" 'adb shell appops get $P GET_USAGE_STATS | tee /dev/stderr | grep -q allow'
adb reboot; timeout 300 adb wait-for-device; timeout 300 adb shell 'while [ "$(getprop sys.boot_completed)" != 1 ]; do sleep 1; done'; sleep 20
check "Vesper runs again after a restart" 'adb shell dumpsys activity services $P | grep -q VesperSpokeService'
shot 2-restarted; adb logcat -d >"$OUT/logcat.txt"
exit $fail
