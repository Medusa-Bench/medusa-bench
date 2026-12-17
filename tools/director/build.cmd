@echo off
rem SPDX-License-Identifier: GPL-3.0-or-later
rem
rem lbench V1-4: offline, reproducible double build of lbench-director.asi (SECV14-4, -12, -15;
rem PV14-3). Pinned MSVC 14.29.30133 / SDK 10.0.19041.0 only; no network command; nothing is
rem downloaded; the pinned ViceHook.dll, the ViceHook source tree and C:\lbench-build\src1 are
rem read only.
rem
rem Usage (always through cmd /d):
rem   cmd /d /c build.cmd <repo dir> <name>
rem     <repo dir>  the lbench checkout; director\** and tools\director\** must be clean in git
rem                 (the recorded tree ids then name exactly the sources built)
rem     <name>      [A-Za-z0-9-]; the two clean roots C:\lbench-build\director\<name>-a and -b and the
rem                 output folder C:\lbench-build\director\<name>-out must not exist (created here)
rem   Inputs read: C:\lbench-build\src1\vicehook (the pinned ViceHook tree, read with git),
rem                %LOCALAPPDATA%\lbench\vicehook\out\ViceHook.dll (the pinned DLL).
rem
rem Order: started with /d; not elevated; CL/_CL_/LINK/_LINK_ unset; argument and root checks;
rem director\** and tools\director\** clean, tree ids recorded; scan-src.ps1 -SelfTest (the A1
rem fixtures); vcvars64 (MSVC 14.29.30133, SDK 10.0.19041.0, x64) with INCLUDE/LIB/LIBPATH under
rem the pinned folders; scan-src.ps1 -Pre (vicehook.def checks (a)-(d), prototype gate, source
rem scan); then for each root: copy the sources, lib /DEF -> <root>\obj\ViceHook.lib, cl, link;
rem then scan-src.ps1 -Post (byte identity, import allowlist and bans, DependentLoadFlags 0x800);
rem then the DLL goes to <name>-out with its SHA-256 and the tree ids in build-record.txt.
rem
rem Flags (SECV14-12, -15): cl /O2 /MT /GS /W4 /WX /TC /DNDEBUG /DWIN32_LEAN_AND_MEAN /Brepro
rem   /experimental:deterministic /pathmap:<root>=. ; link /DLL /MACHINE:X64 /INCREMENTAL:NO
rem   /Brepro /EXPERIMENTAL:DETERMINISTIC /PATHMAP:<root>=. /DEPENDENTLOADFLAG:0x800
rem   /NODEFAULTLIB /ENTRY:lb_dll_entry with libcmt.lib (only the /GS objects are pulled)
rem   libvcruntime.lib kernel32.lib and the generated ViceHook.lib. No /Zi, no /DEBUG, no PDB.
rem   BUILD-DECISION: no UCRT and no CRT startup are linked, because the static UCRT startup
rem   imports the loader lookups that SECV14-4 bans by name ("fix the build, do not widen the list").
rem
rem Exit codes: 0 ok; 10 usage; 11 not cmd /d; 12 elevated; 13 CL/LINK set; 14 git/tree state;
rem 15 root state; 16 toolchain; 17 compile/link; 18 a check failed.

setlocal EnableExtensions DisableDelayedExpansion
set "LB_SYS=C:\Windows\System32"
set "LB_PS=C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"
set "LB_GIT=C:\Program Files\Git\mingw64\bin\git.exe"
set "LB_VSROOT=C:\Program Files (x86)\Microsoft Visual Studio\2019\BuildTools"
set "LB_R_MSVC=C:\Program Files (x86)\Microsoft Visual Studio\2019\BuildTools\VC\Tools\MSVC\14.29.30133\"
set "LB_R_SDKINC=C:\Program Files (x86)\Windows Kits\10\include\10.0.19041.0\"
set "LB_R_SDKLIB=C:\Program Files (x86)\Windows Kits\10\lib\10.0.19041.0\"
set "LB_R_SDKUM=C:\Program Files (x86)\Windows Kits\10\UnionMetadata\10.0.19041.0\"
set "LB_R_SDKREF=C:\Program Files (x86)\Windows Kits\10\References\10.0.19041.0\"
set "LB_R_NETFX=C:\Windows\Microsoft.NET\Framework64\v4.0.30319\"
set "LB_BROOT=C:\lbench-build\director"
set "LB_VHSRC=C:\lbench-build\src1\vicehook"

echo BUILD-DIRECTOR v1

setlocal EnableDelayedExpansion
set "LB_CCL=!CMDCMDLINE!"
set "LB_CCLX=!LB_CCL:/d =!"
if "!LB_CCLX!"=="!LB_CCL!" (set "LB_HASD=0") else (set "LB_HASD=1")
for %%v in (!LB_HASD!) do endlocal & set "LB_HASD=%%v"
if not "%LB_HASD%"=="1" echo REFUSED: start build.cmd as "cmd /d /c build.cmd ..."& exit /b 11

"%LB_SYS%\whoami.exe" /groups | "%LB_SYS%\findstr.exe" /l /c:"S-1-16-12288" /c:"S-1-16-16384" >nul
if not errorlevel 1 echo REFUSED: elevated token [S-1-16-12288 or S-1-16-16384 present]& exit /b 12
"%LB_SYS%\whoami.exe" /groups | "%LB_SYS%\findstr.exe" /l /c:"S-1-16-" >nul
if errorlevel 1 echo REFUSED: no mandatory integrity label in whoami /groups [fail closed]& exit /b 12
echo CHECK elevation: not elevated
if defined CL echo REFUSED: CL is set& exit /b 13
if defined _CL_ echo REFUSED: _CL_ is set& exit /b 13
if defined LINK echo REFUSED: LINK is set& exit /b 13
if defined _LINK_ echo REFUSED: _LINK_ is set& exit /b 13
echo CHECK env: CL _CL_ LINK _LINK_ unset

if "%~2"=="" goto :usage
if not "%~3"=="" goto :usage
set "LB_REPO=%~f1"
set "LB_NAME=%~2"
echo %LB_NAME%| "%LB_SYS%\findstr.exe" /r /x /c:"[A-Za-z0-9-]*" >nul || (echo REFUSED: bad name& exit /b 10)
if not exist "%LB_BROOT%\" echo REFUSED: %LB_BROOT% missing& exit /b 15
set "LB_A=%LB_BROOT%\%LB_NAME%-a"
set "LB_B=%LB_BROOT%\%LB_NAME%-b"
set "LB_OUT=%LB_BROOT%\%LB_NAME%-out"
if exist "%LB_A%" echo REFUSED: %LB_A% exists [clean roots only]& exit /b 15
if exist "%LB_B%" echo REFUSED: %LB_B% exists [clean roots only]& exit /b 15
if exist "%LB_OUT%" echo REFUSED: %LB_OUT% exists& exit /b 15
set "LB_VHDLL=%LOCALAPPDATA%\lbench\vicehook\out\ViceHook.dll"
if not exist "%LB_VHDLL%" echo REFUSED: pinned ViceHook.dll missing& exit /b 15
if not exist "%LB_REPO%\director\director.c" echo REFUSED: no director sources& exit /b 10
echo ARGS repo=%LB_REPO% roots=%LB_A% %LB_B% out=%LB_OUT%

rem ---- git: clean sources and the tree ids (SECV14-15)
set "GIT_CONFIG_NOSYSTEM=1"
set "GIT_CONFIG_GLOBAL=NUL"
set "GIT_TERMINAL_PROMPT=0"
set "GIT_OPTIONAL_LOCKS=0"
set "LB_GITC=-c core.autocrlf=false -c core.fsmonitor=false -c protocol.file.allow=never"
if not exist "%LB_GIT%" echo REFUSED: git.exe missing& exit /b 14
mkdir "%LB_A%" "%LB_A%\src" "%LB_A%\src\gen" "%LB_A%\obj" "%LB_A%\tmp" || exit /b 15
mkdir "%LB_B%" "%LB_B%\src" "%LB_B%\src\gen" "%LB_B%\obj" "%LB_B%\tmp" || exit /b 15
mkdir "%LB_OUT%" || exit /b 15
set "LB_SCR=%LB_A%\tmp\scratch.txt"
set "TMP=%LB_A%\tmp"
set "TEMP=%LB_A%\tmp"
"%LB_GIT%" %LB_GITC% -C "%LB_REPO%" status --porcelain --ignored -- director tools/director > "%LB_SCR%" || (echo REFUSED: git status failed& exit /b 14)
for %%s in ("%LB_SCR%") do if %%~zs gtr 0 type "%LB_SCR%"& echo REFUSED: director\** or tools\director\** not clean& exit /b 14
"%LB_GIT%" %LB_GITC% -C "%LB_REPO%" rev-parse HEAD > "%LB_SCR%" || exit /b 14
set /p LB_HEAD=<"%LB_SCR%"
"%LB_GIT%" %LB_GITC% -C "%LB_REPO%" rev-parse "HEAD^{tree}" > "%LB_SCR%" || exit /b 14
set /p LB_TREE=<"%LB_SCR%"
"%LB_GIT%" %LB_GITC% -C "%LB_REPO%" rev-parse "HEAD:director" > "%LB_SCR%" || exit /b 14
set /p LB_TREE_D=<"%LB_SCR%"
"%LB_GIT%" %LB_GITC% -C "%LB_REPO%" rev-parse "HEAD:tools/director" > "%LB_SCR%" || exit /b 14
set /p LB_TREE_T=<"%LB_SCR%"
echo CHECK sources clean: HEAD %LB_HEAD% tree %LB_TREE% director %LB_TREE_D% tools/director %LB_TREE_T%

rem ---- scan-src self-test (the A1 fixtures) before anything else
"%LB_PS%" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%LB_REPO%\tools\director\scan-src.ps1" -SelfTest -Repo "%LB_REPO%"
if errorlevel 1 echo REFUSED: scan-src self-test& exit /b 18

rem ---- toolchain (pinned), minimal PATH, no current-dir exe search
set "NoDefaultCurrentDirectoryInExePath=1"
set "VSCMD_SKIP_SENDTELEMETRY=1"
set "PATH=%LB_SYS%;C:\Windows;%LB_SYS%\Wbem"
set "INCLUDE="
set "LIB="
set "LIBPATH="
cd /d "%LB_A%\tmp" || exit /b 15
if not exist "%LB_VSROOT%\VC\Auxiliary\Build\vcvars64.bat" echo REFUSED: vcvars64.bat missing& exit /b 16
call "%LB_VSROOT%\VC\Auxiliary\Build\vcvars64.bat" 10.0.19041.0 -vcvars_ver=14.29 > "%LB_SCR%" 2>&1
set "CL="
set "_CL_="
set "LINK="
set "_LINK_="
if /i not "%VCToolsInstallDir%"=="%LB_R_MSVC%" echo REFUSED: VCToolsInstallDir is not MSVC 14.29.30133& exit /b 16
if /i not "%WindowsSDKVersion%"=="10.0.19041.0\" echo REFUSED: WindowsSDKVersion is not 10.0.19041.0& exit /b 16
if /i not "%VSCMD_ARG_TGT_ARCH%"=="x64" echo REFUSED: target arch is not x64& exit /b 16
call :validate_list INCLUDE LB_R_MSVC LB_R_SDKINC || exit /b 16
call :validate_list LIB LB_R_MSVC LB_R_SDKLIB || exit /b 16
call :validate_list LIBPATH LB_R_MSVC LB_R_SDKUM LB_R_SDKREF LB_R_NETFX || exit /b 16
set "LB_CLX=%LB_R_MSVC%bin\Hostx64\x64\cl.exe"
set "LB_LINKX=%LB_R_MSVC%bin\Hostx64\x64\link.exe"
set "LB_LIBX=%LB_R_MSVC%bin\Hostx64\x64\lib.exe"
set "LB_DUMPBIN=%LB_R_MSVC%bin\Hostx64\x64\dumpbin.exe"
for %%x in ("%LB_CLX%" "%LB_LINKX%" "%LB_LIBX%" "%LB_DUMPBIN%") do if not exist %%x echo REFUSED: %%~nxx missing& exit /b 16
echo CHECK toolchain: MSVC 14.29.30133, SDK 10.0.19041.0, x64; INCLUDE LIB LIBPATH validated

rem ---- PV14-3 (a)-(d), the SECV14-4 prototype gate, the source scan
"%LB_PS%" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%LB_REPO%\tools\director\scan-src.ps1" -Pre -Repo "%LB_REPO%" -VhSrc "%LB_VHSRC%" -VhDll "%LB_VHDLL%" -Dumpbin "%LB_DUMPBIN%" -Git "%LB_GIT%"
if errorlevel 1 echo REFUSED: pre-build checks& exit /b 18

rem ---- the two builds
call :build_root "%LB_A%" || exit /b 17
call :build_root "%LB_B%" || exit /b 17

rem ---- A1 post checks
"%LB_PS%" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%LB_REPO%\tools\director\scan-src.ps1" -Post -Repo "%LB_REPO%" -DllA "%LB_A%\obj\lbench-director.asi" -DllB "%LB_B%\obj\lbench-director.asi" -Dumpbin "%LB_DUMPBIN%" > "%LB_OUT%\build-record.txt"
set "LB_POST=%errorlevel%"
type "%LB_OUT%\build-record.txt"
if not "%LB_POST%"=="0" echo FAILED: A1 post-build checks& exit /b 18
copy /y "%LB_A%\obj\lbench-director.asi" "%LB_OUT%\lbench-director.asi" >nul || exit /b 18
>> "%LB_OUT%\build-record.txt" echo HEAD %LB_HEAD%
>> "%LB_OUT%\build-record.txt" echo TREE %LB_TREE%
>> "%LB_OUT%\build-record.txt" echo TREE director %LB_TREE_D%
>> "%LB_OUT%\build-record.txt" echo TREE tools/director %LB_TREE_T%
echo HEAD %LB_HEAD%
echo TREE director %LB_TREE_D% tools/director %LB_TREE_T%
echo OUTPUT %LB_OUT%\lbench-director.asi
echo BUILD OK
exit /b 0

rem ======================================================================== subroutines

:usage
echo usage: cmd /d /c build.cmd ^<repo dir^> ^<name^>
exit /b 10

rem :build_root <root>: copy the sources, generate ViceHook.lib from the .def, compile, link
:build_root
set "LB_R=%~1"
copy /y "%LB_REPO%\director\*.c" "%LB_R%\src\" >nul || exit /b 1
copy /y "%LB_REPO%\director\*.h" "%LB_R%\src\" >nul || exit /b 1
copy /y "%LB_REPO%\director\gen\*.h" "%LB_R%\src\gen\" >nul || exit /b 1
copy /y "%LB_REPO%\director\vicehook.def" "%LB_R%\src\" >nul || exit /b 1
cd /d "%LB_R%" || exit /b 1
set "TMP=%LB_R%\tmp"
set "TEMP=%LB_R%\tmp"
echo CMD lib /DEF ^(%LB_R%^)
"%LB_LIBX%" /NOLOGO /MACHINE:X64 /DEF:src\vicehook.def /OUT:obj\ViceHook.lib || (echo FAILED: lib /DEF& exit /b 1)
set "LB_CF=/nologo /c /O2 /MT /GS /W4 /WX /TC /DNDEBUG /DWIN32_LEAN_AND_MEAN /Brepro /experimental:deterministic /pathmap:%LB_R%=. /Isrc"
set "LB_OBJS="
for %%f in (plan sha256 image dlog motion director os_win backend_vicehook) do (
  "%LB_CLX%" %LB_CF% /Foobj\%%f.obj src\%%f.c || (echo FAILED: cl %%f.c& exit /b 1)
)
"%LB_LINKX%" /NOLOGO /DLL /MACHINE:X64 /INCREMENTAL:NO /Brepro /EXPERIMENTAL:DETERMINISTIC /PATHMAP:%LB_R%=. /DEPENDENTLOADFLAG:0x800 /NODEFAULTLIB /ENTRY:lb_dll_entry /OUT:obj\lbench-director.asi /IMPLIB:obj\lbench-director.lib obj\plan.obj obj\sha256.obj obj\image.obj obj\dlog.obj obj\motion.obj obj\director.obj obj\os_win.obj obj\backend_vicehook.obj obj\ViceHook.lib libcmt.lib libvcruntime.lib kernel32.lib || (echo FAILED: link& exit /b 1)
if exist obj\*.pdb echo FAILED: a .pdb was produced& exit /b 1
echo BUILT %LB_R%\obj\lbench-director.asi
exit /b 0

rem :validate_list <var> <root var>...: every ;-separated entry of %<var>% equals or sits under a root
:validate_list
setlocal EnableDelayedExpansion
set "LB_LIST=!%~1!"
set "LB_VAR=%~1"
set /a LB_N=0
shift
set "LB_ROOTS="
:vl_roots
if "%~1"=="" goto :vl_next
set "LB_ROOTS=!LB_ROOTS! %~1"
shift
goto :vl_roots
:vl_next
if not defined LB_LIST goto :vl_done
set "LB_E="
for /f "tokens=1* delims=;" %%a in ("!LB_LIST!") do set "LB_E=%%a" & set "LB_LIST=%%b"
if not defined LB_E goto :vl_done
set /a LB_N+=1
if not "!LB_E:~-1!"=="\" set "LB_E=!LB_E!\"
set "LB_OK=0"
for %%r in (!LB_ROOTS!) do call :vl_under %%r
if "!LB_OK!"=="0" echo REFUSED: %LB_VAR% entry #!LB_N! is outside the pinned toolchain folders& endlocal & exit /b 1
goto :vl_next
:vl_done
if !LB_N! equ 0 echo REFUSED: %LB_VAR% is empty& endlocal & exit /b 1
echo CHECK %LB_VAR%: !LB_N! entries, all under the pinned roots
endlocal & exit /b 0

:vl_under
set "LB_RT=!%~1!"
set "LB_REST=!LB_E:*%LB_RT%=!"
if /i "!LB_RT!!LB_REST!"=="!LB_E!" set "LB_OK=1"
exit /b 0
