@echo off
rem SPDX-License-Identifier: GPL-3.0-or-later
rem
rem lbench V1-4: offline Director test build and run (A2-A5, SECV14-10/-14 ASan harness).
rem
rem Usage (always through cmd /d):
rem   cmd /d /c test.cmd <repo dir> <name> <lbench.exe>
rem     <repo dir>   the lbench checkout (director\** is read, never written)
rem     <name>       [A-Za-z0-9-] build name; C:\lbench-build\director\<name>-test must not exist
rem     <lbench.exe> a built lbench (writes the decoder corpus with "pack corpus --out" into the
rem                  test root, and reads the C-written mock log with "analyze-director")
rem
rem Writes only under C:\lbench-build\director\<name>-test. Builds with the pinned MSVC 14.29.30133 /
rem SDK 10.0.19041.0: (1) director_tests.exe x64 /MT (mock lb_hook_v1 and lb_os: A2, A3, A4, A5,
rem SECV14-9 run-time guard, decoder corpus and env-cases parity); (2) director_os_tests.exe x64 on
rem the real os_win.c and image.c (FIX-6 loaded-module selection over two stub DLLs, image path rules
rem with a junction, log CREATE_NEW, named objects); (3) the same
rem director_tests.exe for x86 under /fsanitize=address (the pinned install ships the ASan runtime
rem for x86 only, and only the DLL-CRT vcasan.lib; BUILD-DECISION). Every run must exit 0, and the analyzer must accept the log.
rem
rem Exit codes: 0 ok; 10 usage; 11 not cmd /d; 12 elevated; 13 CL/LINK set; 15 root state;
rem 16 toolchain; 17 compile/link; 18 a test failed.

setlocal EnableExtensions DisableDelayedExpansion
set "LB_SYS=C:\Windows\System32"
set "LB_VSROOT=C:\Program Files (x86)\Microsoft Visual Studio\2019\BuildTools"
set "LB_R_MSVC=C:\Program Files (x86)\Microsoft Visual Studio\2019\BuildTools\VC\Tools\MSVC\14.29.30133\"
set "LB_BROOT=C:\lbench-build\director"

echo TEST-CMD v1
setlocal EnableDelayedExpansion
set "LB_CCL=!CMDCMDLINE!"
set "LB_CCLX=!LB_CCL:/d =!"
if "!LB_CCLX!"=="!LB_CCL!" (set "LB_HASD=0") else (set "LB_HASD=1")
for %%v in (!LB_HASD!) do endlocal & set "LB_HASD=%%v"
if not "%LB_HASD%"=="1" echo REFUSED: start test.cmd as "cmd /d /c test.cmd ..."& exit /b 11

"%LB_SYS%\whoami.exe" /groups | "%LB_SYS%\findstr.exe" /l /c:"S-1-16-12288" /c:"S-1-16-16384" >nul
if not errorlevel 1 echo REFUSED: elevated token& exit /b 12
"%LB_SYS%\whoami.exe" /groups | "%LB_SYS%\findstr.exe" /l /c:"S-1-16-" >nul
if errorlevel 1 echo REFUSED: no mandatory integrity label [fail closed]& exit /b 12
echo CHECK elevation: not elevated
if defined CL echo REFUSED: CL is set& exit /b 13
if defined _CL_ echo REFUSED: _CL_ is set& exit /b 13
if defined LINK echo REFUSED: LINK is set& exit /b 13
if defined _LINK_ echo REFUSED: _LINK_ is set& exit /b 13

if "%~3"=="" goto :usage
if not "%~4"=="" goto :usage
set "LB_REPO=%~f1"
set "LB_NAME=%~2"
set "LB_EXE=%~f3"
echo %LB_NAME%| "%LB_SYS%\findstr.exe" /r /x /c:"[A-Za-z0-9-]*" >nul || (echo REFUSED: bad name& exit /b 10)
if not exist "%LB_BROOT%\" echo REFUSED: %LB_BROOT% missing& exit /b 15
set "LB_ROOT=%LB_BROOT%\%LB_NAME%-test"
if exist "%LB_ROOT%" echo REFUSED: %LB_ROOT% exists& exit /b 15
if not exist "%LB_EXE%" echo REFUSED: mbench.exe missing& exit /b 10
set "LB_DIR=%LB_REPO%\director"
if not exist "%LB_DIR%\director.c" echo REFUSED: no director sources& exit /b 10

mkdir "%LB_ROOT%" "%LB_ROOT%\src" "%LB_ROOT%\src\gen" "%LB_ROOT%\src\tests" "%LB_ROOT%\x64" "%LB_ROOT%\x86" "%LB_ROOT%\tmp" "%LB_ROOT%\corpus" "%LB_ROOT%\alog" "%LB_ROOT%\alog-stall" "%LB_ROOT%\alog-motion" "%LB_ROOT%\alog-world" "%LB_ROOT%\alog-drive" "%LB_ROOT%\alog-route" "%LB_ROOT%\alog-probe" "%LB_ROOT%\alog-chain" "%LB_ROOT%\alog-chain2" || exit /b 15
copy /y "%LB_DIR%\*.c" "%LB_ROOT%\src\" >nul || exit /b 15
copy /y "%LB_DIR%\*.h" "%LB_ROOT%\src\" >nul || exit /b 15
copy /y "%LB_DIR%\gen\*.h" "%LB_ROOT%\src\gen\" >nul || exit /b 15
copy /y "%LB_DIR%\tests\*.c" "%LB_ROOT%\src\tests\" >nul || exit /b 15
copy /y "%LB_DIR%\tests\*.h" "%LB_ROOT%\src\tests\" >nul || exit /b 15
copy /y "%LB_DIR%\tests\fixtures.txt" "%LB_ROOT%\src\tests\" >nul || exit /b 15
copy /y "%LB_REPO%\crates\mbench-pack\tests\corpus\env-cases" "%LB_ROOT%\src\tests\env-cases" >nul || exit /b 15
copy /y "%LB_REPO%\crates\mbench-pack\tests\corpus\v15b1-cases" "%LB_ROOT%\src\tests\v15b1-cases" >nul || exit /b 15
copy /y "%LB_REPO%\crates\mbench-pack\tests\corpus\motion-cases" "%LB_ROOT%\src\tests\motion-cases" >nul || exit /b 15
copy /y "%LB_REPO%\crates\mbench-pack\tests\corpus\motion-poses" "%LB_ROOT%\src\tests\motion-poses" >nul || exit /b 15
set "TMP=%LB_ROOT%\tmp"
set "TEMP=%LB_ROOT%\tmp"

rem ---- the decoder corpus from the Rust reference (lbench pack corpus)
"%LB_EXE%" pack corpus --out "%LB_ROOT%\corpus" || (echo FAILED: pack corpus& exit /b 18)

rem ---- the os_win test tree (junction made with mklink /J, no elevation needed)
set "T=%LB_ROOT%\ostree"
mkdir "%T%\one\cache\images" "%T%\jn\cache" "%T%\outside\images" "%T%\dirimg\cache\images\larp-image-a.dll" "%T%\log" || exit /b 15
<nul set /p "=MZok" > "%T%\one\cache\images\larp-image-a.dll"
<nul set /p "=MZok" > "%T%\outside\images\larp-image-a.dll"
mklink /J "%T%\jn\cache\images" "%T%\outside\images" >nul || (echo FAILED: mklink /J& exit /b 15)
rem FIX-6 module-selection tree (the stub DLLs are copied in after the x64 build below)
mkdir "%T%\L1\cache\images" "%T%\L0\cache\images" "%T%\L2\cache\images" "%T%\Lout\cache\images" "%T%\Lout2\cache\images" "%T%\Lname\cache\images" "%T%\Ljn\cache" "%T%\jnout\images" "%T%\Ldup\cache\images" "%T%\dupout\cache\images" || exit /b 15
mklink /J "%T%\Ljn\cache\images" "%T%\jnout\images" >nul || (echo FAILED: mklink /J& exit /b 15)

set "NoDefaultCurrentDirectoryInExePath=1"
set "VSCMD_SKIP_SENDTELEMETRY=1"
set "LB_PATH0=%LB_SYS%;C:\Windows;%LB_SYS%\Wbem"
set "LB_SRCS=src\plan.c src\sha256.c src\image.c src\dlog.c src\motion.c src\director.c src\tests\mock.c src\tests\pe_build.c src\tests\test_main.c"
set "LB_ARGS=src\tests\fixtures.txt src\tests\env-cases corpus"
rem V1-5b.1: the v15b1-cases edge vectors (argv[4]; both the x64 and the x86 ASan run replay them)
set "LB_ARGS=%LB_ARGS% src\tests\v15b1-cases"
rem V1-8 (MO-1a): the lbench-plan/2 motion-cases vectors (argv[5]; both runs replay them)
set "LB_ARGS=%LB_ARGS% src\tests\motion-cases"
rem V1-8 (MO-1b): the Rust reference poses of the motion-a paths (argv[6]; both runs compare the C evaluator)
rem MO-3: argv[7..10] are the smoke, stall, motion and world log out dirs (x64 run only)
set "LB_ARGS=%LB_ARGS% src\tests\motion-poses"

rem ---- x64 (mock suite and the real os_win)
setlocal
set "PATH=%LB_PATH0%"
set "INCLUDE=" & set "LIB=" & set "LIBPATH="
call "%LB_VSROOT%\VC\Auxiliary\Build\vcvars64.bat" 10.0.19041.0 -vcvars_ver=14.29 > "%LB_ROOT%\tmp\vcvars64.txt" 2>&1
set "CL=" & set "_CL_=" & set "LINK=" & set "_LINK_="
if /i not "%VCToolsInstallDir%"=="%LB_R_MSVC%" echo REFUSED: not MSVC 14.29.30133& exit /b 16
if /i not "%WindowsSDKVersion%"=="10.0.19041.0\" echo REFUSED: not SDK 10.0.19041.0& exit /b 16
cd /d "%LB_ROOT%" || exit /b 15
rem V1-8 (MO-1b): LB_DIRECTOR_TESTS adds the Director's test-support entry points (never set by build.cmd)
cl /nologo /W4 /WX /O2 /MT /TC /GS /D_CRT_SECURE_NO_WARNINGS /DWIN32_LEAN_AND_MEAN /DLB_DIRECTOR_TESTS /Isrc /Fox64\ /Fe:x64\director_tests.exe %LB_SRCS% || (echo FAILED: x64 build& exit /b 17)
cl /nologo /W4 /WX /O2 /MT /TC /GS /D_CRT_SECURE_NO_WARNINGS /DWIN32_LEAN_AND_MEAN /DUNICODE /D_UNICODE /Isrc /Fox64\ /Fe:x64\director_os_tests.exe src\os_win.c src\image.c src\tests\test_os_win.c || (echo FAILED: x64 os build& exit /b 17)
rem FIX-6: two stub DLLs (no imports, no entry point); /Brepro makes each TimeDateStamp a content hash
cl /nologo /W4 /WX /O2 /GS- /TC /Brepro /DLB_STUB_ID=1 /LD /Fox64\img_stub_g.obj /Fe:x64\img_stub_g.dll src\tests\img_stub.c /link /NOENTRY /NODEFAULTLIB /Brepro || (echo FAILED: img_stub_g build& exit /b 17)
cl /nologo /W4 /WX /O2 /GS- /TC /Brepro /DLB_STUB_ID=2 /LD /Fox64\img_stub_o.obj /Fe:x64\img_stub_o.dll src\tests\img_stub.c /link /NOENTRY /NODEFAULTLIB /Brepro || (echo FAILED: img_stub_o build& exit /b 17)
for %%n in (1 2 4 5) do copy /y x64\img_stub_o.dll "%T%\L1\cache\images\larp-image-000000000000000%%n.dll" >nul || exit /b 15
copy /y x64\img_stub_g.dll "%T%\L1\cache\images\larp-image-0000000000000003.dll" >nul || exit /b 15
for %%n in (1 2 3) do copy /y x64\img_stub_o.dll "%T%\L0\cache\images\larp-image-00000000000000b%%n.dll" >nul || exit /b 15
for %%n in (1 2) do copy /y x64\img_stub_g.dll "%T%\L2\cache\images\larp-image-00000000000000c%%n.dll" >nul || exit /b 15
copy /y x64\img_stub_g.dll "%T%\outside\images\larp-image-00000000000000d1.dll" >nul || exit /b 15
copy /y x64\img_stub_g.dll "%T%\Lout2\cache\images\larp-image-00000000000000e1.dll" >nul || exit /b 15
copy /y x64\img_stub_g.dll "%T%\Lname\cache\images\larp-image-zz.dll" >nul || exit /b 15
copy /y x64\img_stub_g.dll "%T%\jnout\images\larp-image-00000000000000f1.dll" >nul || exit /b 15
copy /y x64\img_stub_g.dll "%T%\Ldup\cache\images\larp-image-00000000000000d2.dll" >nul || exit /b 15
copy /y x64\img_stub_g.dll "%T%\dupout\cache\images\larp-image-00000000000000d2.dll" >nul || exit /b 15
echo RUN x64 director_tests
x64\director_tests.exe %LB_ARGS% alog alog-stall alog-motion alog-world alog-drive alog-route alog-probe alog-chain alog-chain2 || (echo FAILED: x64 director_tests& exit /b 18)
echo RUN x64 director_os_tests
x64\director_os_tests.exe "%T%" || (echo FAILED: x64 director_os_tests& exit /b 18)
endlocal

rem ---- the C-written mock log through the Rust analyzer (writer/reader grammar parity)
<nul set /p "=ViceHook 0.6.0 loaded" > "%LB_ROOT%\alog\ViceHook.log"
echo.>> "%LB_ROOT%\alog\ViceHook.log"
"%LB_EXE%" analyze-director --dir "%LB_ROOT%\alog" --marker-held > "%LB_ROOT%\tmp\analyze.txt" 2>&1
if errorlevel 1 type "%LB_ROOT%\tmp\analyze.txt"& echo FAILED: analyze-director refused the C-written log& exit /b 18
"%LB_SYS%\findstr.exe" /l /c:"valid true" "%LB_ROOT%\tmp\analyze.txt" >nul || (type "%LB_ROOT%\tmp\analyze.txt"& echo FAILED: analyze-director: run not valid& exit /b 18)
echo CHECK analyze-director accepts the C-written log

rem ---- FIX-8: the C-written stall-run log (2 STALL lines, 1 in a window) through the Rust analyzer
<nul set /p "=ViceHook 0.6.0 loaded" > "%LB_ROOT%\alog-stall\ViceHook.log"
echo.>> "%LB_ROOT%\alog-stall\ViceHook.log"
"%LB_EXE%" analyze-director --dir "%LB_ROOT%\alog-stall" --marker-held > "%LB_ROOT%\tmp\analyze-stall.txt" 2>&1
if errorlevel 1 type "%LB_ROOT%\tmp\analyze-stall.txt"& echo FAILED: analyze-director refused the C-written stall log& exit /b 18
"%LB_SYS%\findstr.exe" /l /c:"valid true" "%LB_ROOT%\tmp\analyze-stall.txt" >nul || (type "%LB_ROOT%\tmp\analyze-stall.txt"& echo FAILED: analyze-director: stall run not valid& exit /b 18)
"%LB_EXE%" analyze-director --dir "%LB_ROOT%\alog-stall" --marker-held --json > "%LB_ROOT%\tmp\analyze-stall.json" 2>&1
if errorlevel 1 type "%LB_ROOT%\tmp\analyze-stall.json"& echo FAILED: analyze-director --json refused the C-written stall log& exit /b 18
"%LB_SYS%\findstr.exe" /l /c:"\"stalls\": 2," "%LB_ROOT%\tmp\analyze-stall.json" >nul || (type "%LB_ROOT%\tmp\analyze-stall.json"& echo FAILED: analyze-director: stalls is not 2& exit /b 18)
"%LB_SYS%\findstr.exe" /l /c:"\"window_stalls\": 1," "%LB_ROOT%\tmp\analyze-stall.json" >nul || (type "%LB_ROOT%\tmp\analyze-stall.json"& echo FAILED: analyze-director: window_stalls is not 1& exit /b 18)
echo CHECK analyze-director accepts the C-written stall log: stalls 2, window_stalls 1

rem ---- V1-8 (MO-1b): the C-written motion-run log (MOTION lines, WINDOW qpc0_ms) through the Rust analyzer
<nul set /p "=ViceHook 0.6.0 loaded" > "%LB_ROOT%\alog-motion\ViceHook.log"
echo.>> "%LB_ROOT%\alog-motion\ViceHook.log"
"%LB_EXE%" analyze-director --dir "%LB_ROOT%\alog-motion" --marker-held --json > "%LB_ROOT%\tmp\analyze-motion.json" 2>&1
if errorlevel 1 type "%LB_ROOT%\tmp\analyze-motion.json"& echo FAILED: analyze-director refused the C-written motion log& exit /b 18
"%LB_SYS%\findstr.exe" /l /c:"\"exhausted\": false" "%LB_ROOT%\tmp\analyze-motion.json" >nul || (type "%LB_ROOT%\tmp\analyze-motion.json"& echo FAILED: analyze-director: no MOTION facts& exit /b 18)
"%LB_SYS%\findstr.exe" /l /c:"\"window_exclusions\": []" "%LB_ROOT%\tmp\analyze-motion.json" >nul || (type "%LB_ROOT%\tmp\analyze-motion.json"& echo FAILED: analyze-director: motion windows excluded& exit /b 18)
"%LB_SYS%\findstr.exe" /l /c:"qpc0" "%LB_ROOT%\tmp\analyze-motion.json" >nul && (echo FAILED: analyze-director serialised qpc0_ms& exit /b 18)
echo CHECK analyze-director accepts the C-written motion log: MOTION parsed, no window excluded, qpc0_ms not serialised

rem ---- MO-3: the C-written sterile world log (READBACK clock/weather at PIN and window open, DENSITY) through the Rust analyzer
<nul set /p "=ViceHook 0.6.0 loaded" > "%LB_ROOT%\alog-world\ViceHook.log"
echo.>> "%LB_ROOT%\alog-world\ViceHook.log"
"%LB_EXE%" analyze-director --dir "%LB_ROOT%\alog-world" --marker-held --json > "%LB_ROOT%\tmp\analyze-world.json" 2>&1
if errorlevel 1 type "%LB_ROOT%\tmp\analyze-world.json"& echo FAILED: analyze-director refused the C-written world log& exit /b 18
"%LB_SYS%\findstr.exe" /l /c:"\"missed\": 0" "%LB_ROOT%\tmp\analyze-world.json" >nul || (type "%LB_ROOT%\tmp\analyze-world.json"& echo FAILED: analyze-director: no DENSITY facts& exit /b 18)
"%LB_SYS%\findstr.exe" /l /c:"\"at_open\": true" "%LB_ROOT%\tmp\analyze-world.json" >nul || (type "%LB_ROOT%\tmp\analyze-world.json"& echo FAILED: analyze-director: no window-open readback& exit /b 18)
"%LB_SYS%\findstr.exe" /l /c:"\"window_exclusions\": []" "%LB_ROOT%\tmp\analyze-world.json" >nul || (type "%LB_ROOT%\tmp\analyze-world.json"& echo FAILED: analyze-director: world window excluded& exit /b 18)
"%LB_SYS%\findstr.exe" /l /c:"\"invalid\": []" "%LB_ROOT%\tmp\analyze-world.json" >nul || (type "%LB_ROOT%\tmp\analyze-world.json"& echo FAILED: analyze-director: world run invalid& exit /b 18)
echo CHECK analyze-director accepts the C-written world log: DENSITY parsed, window-open readbacks, nothing excluded

rem ---- R21 S4a/S5: the C-written seat/drive-run log (SEAT, DRIVE) through the Rust analyzer
<nul set /p "=ViceHook 0.6.0 loaded" > "%LB_ROOT%\alog-drive\ViceHook.log"
echo.>> "%LB_ROOT%\alog-drive\ViceHook.log"
"%LB_EXE%" analyze-director --dir "%LB_ROOT%\alog-drive" --marker-held --json > "%LB_ROOT%\tmp\analyze-drive.json" 2>&1
if errorlevel 1 type "%LB_ROOT%\tmp\analyze-drive.json"& echo FAILED: analyze-director refused the C-written drive log& exit /b 18
"%LB_SYS%\findstr.exe" /l /c:"\"invalid\": []" "%LB_ROOT%\tmp\analyze-drive.json" >nul || (type "%LB_ROOT%\tmp\analyze-drive.json"& echo FAILED: analyze-director: drive run invalid& exit /b 18)
"%LB_SYS%\findstr.exe" /l /c:"\"window_exclusions\": []" "%LB_ROOT%\tmp\analyze-drive.json" >nul || (type "%LB_ROOT%\tmp\analyze-drive.json"& echo FAILED: analyze-director: drive window excluded& exit /b 18)
echo CHECK analyze-director accepts the C-written seat/drive log: valid, nothing excluded

rem ---- R21 S4b/S6: the C-written drive-run and route-probe logs (ROUTE lines) through the Rust analyzer
for %%d in (alog-route alog-probe) do (
<nul set /p "=ViceHook 0.6.0 loaded" > "%LB_ROOT%\%%d\ViceHook.log"
echo.>> "%LB_ROOT%\%%d\ViceHook.log"
)
"%LB_EXE%" analyze-director --dir "%LB_ROOT%\alog-route" --marker-held --json > "%LB_ROOT%\tmp\analyze-route.json" 2>&1
if errorlevel 1 type "%LB_ROOT%\tmp\analyze-route.json"& echo FAILED: analyze-director refused the C-written drive-run log& exit /b 18
"%LB_SYS%\findstr.exe" /l /c:"\"invalid\": []" "%LB_ROOT%\tmp\analyze-route.json" >nul || (type "%LB_ROOT%\tmp\analyze-route.json"& echo FAILED: analyze-director: drive run invalid& exit /b 18)
"%LB_SYS%\findstr.exe" /l /c:"\"code\": \"UNTRIED\"" "%LB_ROOT%\tmp\analyze-route.json" >nul || (type "%LB_ROOT%\tmp\analyze-route.json"& echo FAILED: analyze-director: no ROUTE facts& exit /b 18)
"%LB_EXE%" analyze-director --dir "%LB_ROOT%\alog-probe" --marker-held --json > "%LB_ROOT%\tmp\analyze-probe.json" 2>&1
if errorlevel 1 type "%LB_ROOT%\tmp\analyze-probe.json"& echo FAILED: analyze-director refused the C-written probe log& exit /b 18
"%LB_SYS%\findstr.exe" /l /c:"\"invalid\": []" "%LB_ROOT%\tmp\analyze-probe.json" >nul || (type "%LB_ROOT%\tmp\analyze-probe.json"& echo FAILED: analyze-director: probe run invalid& exit /b 18)
echo CHECK analyze-director accepts the C-written drive and probe logs: valid, ROUTE parsed
rem OL1: the one-launch chain (a seated drive scene, then a spawn scene with RESET): valid, nothing excluded
"%LB_EXE%" analyze-director --dir "%LB_ROOT%\alog-chain" --marker-held --json > "%LB_ROOT%\tmp\analyze-chain.json" 2>&1
if errorlevel 1 type "%LB_ROOT%\tmp\analyze-chain.json"& echo FAILED: analyze-director refused the C-written chain log& exit /b 18
"%LB_SYS%\findstr.exe" /l /c:"\"invalid\": []" "%LB_ROOT%\tmp\analyze-chain.json" >nul || (type "%LB_ROOT%\tmp\analyze-chain.json"& echo FAILED: analyze-director: chain run invalid& exit /b 18)
"%LB_SYS%\findstr.exe" /l /c:"\"window_exclusions\": []" "%LB_ROOT%\tmp\analyze-chain.json" >nul || (type "%LB_ROOT%\tmp\analyze-chain.json"& echo FAILED: analyze-director: chain window excluded& exit /b 18)
echo CHECK analyze-director accepts the C-written one-launch chain log: valid, nothing excluded
rem OL2: two drives in one launch (two seated scenes, a RESET after each, then the spawn scene): valid, nothing excluded
"%LB_EXE%" analyze-director --dir "%LB_ROOT%\alog-chain2" --marker-held --json > "%LB_ROOT%\tmp\analyze-chain2.json" 2>&1
if errorlevel 1 type "%LB_ROOT%\tmp\analyze-chain2.json"& echo FAILED: analyze-director refused the C-written two-drive chain log& exit /b 18
"%LB_SYS%\findstr.exe" /l /c:"\"invalid\": []" "%LB_ROOT%\tmp\analyze-chain2.json" >nul || (type "%LB_ROOT%\tmp\analyze-chain2.json"& echo FAILED: analyze-director: two-drive chain run invalid& exit /b 18)
"%LB_SYS%\findstr.exe" /l /c:"\"window_exclusions\": []" "%LB_ROOT%\tmp\analyze-chain2.json" >nul || (type "%LB_ROOT%\tmp\analyze-chain2.json"& echo FAILED: analyze-director: two-drive chain window excluded& exit /b 18)
echo CHECK analyze-director accepts the C-written two-drive one-launch chain log: valid, nothing excluded

rem ---- x86 ASan harness (same suite; zero ASan reports = exit 0)
setlocal
set "PATH=%LB_PATH0%"
set "INCLUDE=" & set "LIB=" & set "LIBPATH="
call "%LB_VSROOT%\VC\Auxiliary\Build\vcvarsall.bat" x64_x86 10.0.19041.0 -vcvars_ver=14.29 > "%LB_ROOT%\tmp\vcvars86.txt" 2>&1
set "CL=" & set "_CL_=" & set "LINK=" & set "_LINK_="
if /i not "%VCToolsInstallDir%"=="%LB_R_MSVC%" echo REFUSED: not MSVC 14.29.30133& exit /b 16
if /i not "%VSCMD_ARG_TGT_ARCH%"=="x86" echo REFUSED: target arch is not x86& exit /b 16
cd /d "%LB_ROOT%" || exit /b 15
cl /nologo /W4 /WX /Od /Zi /MD /TC /fsanitize=address /D_CRT_SECURE_NO_WARNINGS /DWIN32_LEAN_AND_MEAN /DLB_DIRECTOR_TESTS /Isrc /Fox86\ /Fdx86\ /Fe:x86\director_tests_asan.exe %LB_SRCS% || (echo FAILED: x86 ASan build& exit /b 17)
cl /nologo /Od /Zi /MD /TC /fsanitize=address /Fox86\ /Fdx86\ /Fe:x86\asan_canary.exe src\tests\asan_canary.c || (echo FAILED: x86 ASan canary build& exit /b 17)
rem The 14.29 ASan runtime needs the 14.29 CRT: it is put app-local from the pinned install's
rem redist folder (the newer system vcruntime140.dll makes the runtime's init fail, 0xC0000142).
copy /y "%LB_VSROOT%\VC\Redist\MSVC\14.29.30133\x86\Microsoft.VC142.CRT\vcruntime140.dll" x86\ >nul || exit /b 16
copy /y "%LB_VSROOT%\VC\Redist\MSVC\14.29.30133\x86\Microsoft.VC142.CRT\msvcp140.dll" x86\ >nul || exit /b 16
set "PATH=%LB_R_MSVC%bin\Hostx64\x86;%PATH%"
set "ASAN_OPTIONS=halt_on_error=1:detect_leaks=0"
echo RUN x86 ASan canary (must fail)
x86\asan_canary.exe > "%LB_ROOT%\tmp\canary.txt" 2>&1
if not errorlevel 1 echo FAILED: the ASan canary did not fail: sanitizer inactive& exit /b 18
"%LB_SYS%\findstr.exe" /l /c:"AddressSanitizer: heap-buffer-overflow" "%LB_ROOT%\tmp\canary.txt" >nul || (type "%LB_ROOT%\tmp\canary.txt"& echo FAILED: no ASan report from the canary& exit /b 18)
echo CHECK ASan active: canary reported heap-buffer-overflow
echo RUN x86 ASan director_tests
x86\director_tests_asan.exe %LB_ARGS% || (echo FAILED: x86 ASan director_tests& exit /b 18)
endlocal

echo TEST OK
exit /b 0

:usage
echo usage: cmd /d /c test.cmd ^<repo dir^> ^<name^> ^<lbench.exe^>
exit /b 10
