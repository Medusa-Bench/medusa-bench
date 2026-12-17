@echo off
rem SPDX-License-Identifier: GPL-3.0-or-later
rem
rem lbench S6-0: offline build of ViceHook.dll and selftest.exe from the pinned, reviewed tree.
rem PLAN-S6 section 3.3 as amended by R1-4, R1-5, R1-6, R1-8, R1-17 and R1-18. No network command,
rem no CMake, nothing else is built (no ViceMenu.asi, SpawnLab.asi, testplugin.asi).
rem
rem Usage (always through cmd /d, R1-6):
rem   cmd /d /c build.cmd <src dir> <out dir>
rem     <src dir>  holds vicehook\ and minhook\ checkouts at the pins below; <src dir>\obj must not
rem                exist (it is created and holds the objects and the .lib/.exp files).
rem     <out dir>  must exist and be empty; it receives ViceHook.dll and selftest.exe only.
rem     TMP/TEMP are set to <src dir>\..\tmp, which must exist (R1-17: transient files stay inside
rem     the owned build root).
rem   cmd /d /c build.cmd /check-elevation-from <file>
rem     Runs only the elevation check on canned "whoami /groups" text and exits (R1-18). Never builds.
rem
rem Order of checks (all before the first cl call): started with /d; not elevated (R1-4); CL, _CL_,
rem LINK, _LINK_ unset (R1-6); HEAD, HEAD^{tree} and a clean "status --porcelain --ignored" of both
rem checkouts equal the pins; out dir empty, obj dir absent, tmp dir present; vcvars64 (VS 2019 Build
rem Tools, MSVC 14.29.30133, SDK 10.0.19041.0) with telemetry off; the four variables cleared again;
rem every INCLUDE, LIB and LIBPATH entry under the pinned MSVC, SDK or .NET Framework folders.
rem
rem Flags (PLAN-S6 section 3.3 table; each cites CMakeLists.txt at the pin or CMake's MSVC defaults):
rem   C++:  /std:c++17 (CMAKE_CXX_STANDARD 17); /O2 /Ob2 /DNDEBUG /GR (CMake Release default);
rem         /MT (CMAKE_MSVC_RUNTIME_LIBRARY MultiThreaded); /DNOMINMAX /DWIN32_LEAN_AND_MEAN
rem         (add_compile_definitions); /W4 /EHa for ViceHook, /EHa for selftest (target_compile_options;
rem         CMake's default /EHsc is not passed); /I minhook\include (minhook PUBLIC include dir).
rem   C:    MinHook buffer.c hook.c trampoline.c hde\hde64.c with /O2 /Ob2 /DNDEBUG /MT
rem         /DNOMINMAX /DWIN32_LEAN_AND_MEAN /I minhook\include; linked as objects.
rem   link: psapi.lib (target_link_libraries) + CMake's default CMAKE_CXX_STANDARD_LIBRARIES
rem         (kernel32 user32 gdi32 winspool shell32 ole32 oleaut32 uuid comdlg32 advapi32; only
rem         referenced ones become imports) + d2d1 dwrite windowscodecs (overlay.cpp pragmas).
rem   lbench additions: /Brepro on cl and link; no /Zi, no /DEBUG (no PDB, no PDB path);
rem         /showIncludes (R1-5 include closure: MSVC 14.29 prints the "Note: including file:"
rem         lines on stdout, so they land in the caller's build log, which the caller checks with
rem         scan-src.ps1 -IncludeLog);
rem         link /DLL /MACHINE:X64 /NOLOGO /INCREMENTAL:NO.
rem
rem Exit codes: 0 ok; 10 usage; 11 not started with cmd /d; 12 elevated, or no integrity label
rem found; 13 CL/_CL_/LINK/_LINK_ set; 14 wrong tree or git failure; 15 out/obj/tmp state;
rem 16 toolchain, vcvars or INCLUDE/LIB/LIBPATH validation; 17 compile or link failure;
rem 18 output check failure.

setlocal EnableExtensions DisableDelayedExpansion

set "LB_VH_COMMIT=61ea9b70f4b6ed92b6d3639b09e44f038740b887"
set "LB_VH_TREE=2883ce8ecd6434eb5eed93cf9e8ad7b074d06e8a"
set "LB_MH_COMMIT=9fbd087432700d73fc571118d6a9697a36443d88"
set "LB_MH_TREE=d9f995c2ac605378a3a3e379f8cbb6e4ec7c25af"
set "LB_SYS=C:\Windows\System32"
set "LB_GIT=C:\Program Files\Git\mingw64\bin\git.exe"
set "LB_VSROOT=C:\Program Files (x86)\Microsoft Visual Studio\2019\BuildTools"
set "LB_R_MSVC=C:\Program Files (x86)\Microsoft Visual Studio\2019\BuildTools\VC\Tools\MSVC\14.29.30133\"
set "LB_R_SDKINC=C:\Program Files (x86)\Windows Kits\10\include\10.0.19041.0\"
set "LB_R_SDKLIB=C:\Program Files (x86)\Windows Kits\10\lib\10.0.19041.0\"
set "LB_R_SDKUM=C:\Program Files (x86)\Windows Kits\10\UnionMetadata\10.0.19041.0\"
set "LB_R_SDKREF=C:\Program Files (x86)\Windows Kits\10\References\10.0.19041.0\"
set "LB_R_NETFX=C:\Windows\Microsoft.NET\Framework64\v4.0.30319\"

echo BUILD-CMD v1

rem ---- R1-6: refuse unless this cmd.exe was started with /d (no AutoRun)
setlocal EnableDelayedExpansion
set "LB_CCL=!CMDCMDLINE!"
set "LB_CCLX=!LB_CCL:/d =!"
if "!LB_CCLX!"=="!LB_CCL!" (set "LB_HASD=0") else (set "LB_HASD=1")
for %%v in (!LB_HASD!) do endlocal & set "LB_HASD=%%v"
if not "%LB_HASD%"=="1" echo REFUSED: start build.cmd as "cmd /d /c build.cmd ..." [R1-6]& exit /b 11

rem ---- mode: elevation check on canned text only (R1-18)
if /i "%~1"=="/check-elevation-from" goto :mode_elev

rem ---- R1-4: refuse when elevated (live whoami /groups; both sides of the pipe are external programs)
"%LB_SYS%\whoami.exe" /groups | "%LB_SYS%\findstr.exe" /l /c:"S-1-16-12288" /c:"S-1-16-16384" >nul
if not errorlevel 1 echo REFUSED: elevated token [S-1-16-12288 or S-1-16-16384 present, R1-4]& exit /b 12
"%LB_SYS%\whoami.exe" /groups | "%LB_SYS%\findstr.exe" /l /c:"S-1-16-" >nul
if errorlevel 1 echo REFUSED: no mandatory integrity label in whoami /groups [fail closed, R1-4]& exit /b 12
echo CHECK elevation: not elevated

rem ---- R1-6: refuse inherited compiler/linker option variables
if defined CL echo REFUSED: CL is set [R1-6]& exit /b 13
if defined _CL_ echo REFUSED: _CL_ is set [R1-6]& exit /b 13
if defined LINK echo REFUSED: LINK is set [R1-6]& exit /b 13
if defined _LINK_ echo REFUSED: _LINK_ is set [R1-6]& exit /b 13
echo CHECK env: CL _CL_ LINK _LINK_ unset

rem ---- arguments
if "%~1"=="" goto :usage
if "%~2"=="" goto :usage
if not "%~3"=="" goto :usage
set "LB_SRC=%~f1"
set "LB_OUT=%~f2"
if "%LB_SRC:~-1%"=="\" set "LB_SRC=%LB_SRC:~0,-1%"
if "%LB_OUT:~-1%"=="\" set "LB_OUT=%LB_OUT:~0,-1%"
for %%p in ("%LB_SRC%\..") do set "LB_ROOT=%%~fp"
if "%LB_ROOT:~-1%"=="\" set "LB_ROOT=%LB_ROOT:~0,-1%"
set "LB_TMP=%LB_ROOT%\tmp"
set "LB_VH=%LB_SRC%\vicehook"
set "LB_MH=%LB_SRC%\minhook"
set "LB_OBJ=%LB_SRC%\obj"
echo ARGS src=%LB_SRC% out=%LB_OUT% tmp=%LB_TMP%
if not exist "%LB_TMP%\" echo REFUSED: tmp dir missing& exit /b 15
set "TMP=%LB_TMP%"
set "TEMP=%LB_TMP%"
set "LB_SCR=%LB_TMP%\build-cmd-scratch.txt"

rem ---- pinned trees (git by absolute path; no system or global git config; no fsmonitor)
set "GIT_CONFIG_NOSYSTEM=1"
set "GIT_CONFIG_GLOBAL=NUL"
set "GIT_TERMINAL_PROMPT=0"
set "GIT_OPTIONAL_LOCKS=0"
set "LB_GITC=-c core.autocrlf=false -c core.symlinks=false -c protocol.file.allow=never -c core.fsmonitor=false"
if not exist "%LB_GIT%" echo REFUSED: git.exe missing& exit /b 14
call :tree_check "%LB_VH%" vicehook %LB_VH_COMMIT% %LB_VH_TREE% || exit /b 14
call :tree_check "%LB_MH%" minhook %LB_MH_COMMIT% %LB_MH_TREE% || exit /b 14

rem ---- out dir empty, obj dir absent
if not exist "%LB_OUT%\" echo REFUSED: out dir missing& exit /b 15
dir /a /b "%LB_OUT%" > "%LB_SCR%" 2>nul
for %%s in ("%LB_SCR%") do if %%~zs gtr 0 echo REFUSED: out dir not empty& exit /b 15
if exist "%LB_OBJ%" echo REFUSED: obj dir exists& exit /b 15
echo CHECK out dir empty, obj dir absent

rem ---- toolchain environment (R1-6); cwd = protected tmp, no current-dir exe search, minimal PATH
cd /d "%LB_TMP%" || exit /b 15
set "NoDefaultCurrentDirectoryInExePath=1"
set "VSCMD_SKIP_SENDTELEMETRY=1"
set "PATH=%LB_SYS%;C:\Windows;%LB_SYS%\Wbem"
set "INCLUDE="
set "LIB="
set "LIBPATH="
if not exist "%LB_VSROOT%\VC\Auxiliary\Build\vcvars64.bat" echo REFUSED: vcvars64.bat missing& exit /b 16
echo CMD call "%LB_VSROOT%\VC\Auxiliary\Build\vcvars64.bat" 10.0.19041.0 -vcvars_ver=14.29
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
set "LB_CL=%LB_R_MSVC%bin\Hostx64\x64\cl.exe"
set "LB_LINK=%LB_R_MSVC%bin\Hostx64\x64\link.exe"
if not exist "%LB_CL%" echo REFUSED: cl.exe missing& exit /b 16
if not exist "%LB_LINK%" echo REFUSED: link.exe missing& exit /b 16
echo CHECK toolchain: MSVC 14.29.30133, SDK 10.0.19041.0, x64; INCLUDE LIB LIBPATH validated
"%LB_CL%" 2> "%LB_SCR%" >nul
set /p LB_BANNER=<"%LB_SCR%"
echo CL-BANNER %LB_BANNER%
del /q "%LB_SCR%"

rem ---- compile
mkdir "%LB_OBJ%" "%LB_OBJ%\mh" "%LB_OBJ%\dll" "%LB_OBJ%\st" || exit /b 15
set "LB_CF=/nologo /c /O2 /Ob2 /DNDEBUG /MT /DNOMINMAX /DWIN32_LEAN_AND_MEAN /Brepro /showIncludes"
set "LB_CXXF=/nologo /c /std:c++17 /O2 /Ob2 /DNDEBUG /GR /MT /DNOMINMAX /DWIN32_LEAN_AND_MEAN /Brepro /showIncludes"

for %%f in (buffer hook trampoline) do call :cc mh %%f "%LB_MH%\src\%%f.c" "%LB_CF%" || exit /b 17
call :cc mh hde64 "%LB_MH%\src\hde\hde64.c" "%LB_CF%" || exit /b 17
for %%f in (core overlay console trace input spawn flow) do call :cc dll %%f "%LB_VH%\src\%%f.cpp" "%LB_CXXF% /W4 /EHa" || exit /b 17
call :cc st selftest "%LB_VH%\tests\selftest.cpp" "%LB_CXXF% /EHa" || exit /b 17
for %%f in (overlay console trace input spawn flow) do call :cc st %%f "%LB_VH%\src\%%f.cpp" "%LB_CXXF% /EHa" || exit /b 17

rem ---- link
set "LB_MHOBJ="%LB_OBJ%\mh\buffer.obj" "%LB_OBJ%\mh\hook.obj" "%LB_OBJ%\mh\trampoline.obj" "%LB_OBJ%\mh\hde64.obj""
set "LB_LIBS=psapi.lib kernel32.lib user32.lib gdi32.lib winspool.lib shell32.lib ole32.lib oleaut32.lib uuid.lib comdlg32.lib advapi32.lib"
set "LB_LF=/NOLOGO /MACHINE:X64 /INCREMENTAL:NO /Brepro"

set "LB_DLLOBJ="%LB_OBJ%\dll\core.obj" "%LB_OBJ%\dll\overlay.obj" "%LB_OBJ%\dll\console.obj" "%LB_OBJ%\dll\trace.obj" "%LB_OBJ%\dll\input.obj" "%LB_OBJ%\dll\spawn.obj" "%LB_OBJ%\dll\flow.obj""
set "LB_STOBJ="%LB_OBJ%\st\selftest.obj" "%LB_OBJ%\st\overlay.obj" "%LB_OBJ%\st\console.obj" "%LB_OBJ%\st\trace.obj" "%LB_OBJ%\st\input.obj" "%LB_OBJ%\st\spawn.obj" "%LB_OBJ%\st\flow.obj""

echo STAMP %DATE% %TIME% link ViceHook.dll
echo CMD "%LB_LINK%" %LB_LF% /DLL /OUT:"%LB_OBJ%\ViceHook.dll" /IMPLIB:"%LB_OBJ%\ViceHook.lib" %LB_DLLOBJ% %LB_MHOBJ% %LB_LIBS%
"%LB_LINK%" %LB_LF% /DLL /OUT:"%LB_OBJ%\ViceHook.dll" /IMPLIB:"%LB_OBJ%\ViceHook.lib" %LB_DLLOBJ% %LB_MHOBJ% %LB_LIBS%
if errorlevel 1 echo FAILED: link ViceHook.dll& exit /b 17

echo STAMP %DATE% %TIME% link selftest.exe
echo CMD "%LB_LINK%" %LB_LF% /OUT:"%LB_OBJ%\selftest.exe" /IMPLIB:"%LB_OBJ%\selftest.lib" %LB_STOBJ% %LB_MHOBJ% %LB_LIBS%
"%LB_LINK%" %LB_LF% /OUT:"%LB_OBJ%\selftest.exe" /IMPLIB:"%LB_OBJ%\selftest.lib" %LB_STOBJ% %LB_MHOBJ% %LB_LIBS%
if errorlevel 1 echo FAILED: link selftest.exe& exit /b 17
echo STAMP %DATE% %TIME% link done

rem ---- outputs: exactly ViceHook.dll and selftest.exe move to <out dir>; no .asi, no .pdb anywhere
if exist "%LB_OBJ%\*.asi" echo FAILED: an .asi was produced& exit /b 18
if exist "%LB_OBJ%\*.pdb" echo FAILED: a .pdb was produced& exit /b 18
move /y "%LB_OBJ%\ViceHook.dll" "%LB_OUT%\ViceHook.dll" >nul || exit /b 18
move /y "%LB_OBJ%\selftest.exe" "%LB_OUT%\selftest.exe" >nul || exit /b 18
echo OUTPUT %LB_OUT%\ViceHook.dll
echo OUTPUT %LB_OUT%\selftest.exe
echo BUILD OK
exit /b 0

rem ======================================================================== subroutines

:usage
echo usage: cmd /d /c build.cmd ^<src dir^> ^<out dir^>
echo        cmd /d /c build.cmd /check-elevation-from ^<file^>
exit /b 10

:mode_elev
if "%~2"=="" goto :usage
if not "%~3"=="" goto :usage
if not exist "%~2" echo REFUSED: fixture missing& exit /b 10
"%LB_SYS%\findstr.exe" /l /c:"S-1-16-12288" /c:"S-1-16-16384" "%~2" >nul
if not errorlevel 1 echo REFUSED: elevated token [S-1-16-12288 or S-1-16-16384 present, R1-4]& exit /b 12
"%LB_SYS%\findstr.exe" /l /c:"S-1-16-" "%~2" >nul
if errorlevel 1 echo REFUSED: no mandatory integrity label [fail closed, R1-4]& exit /b 12
echo CHECK elevation: not elevated [canned input]
exit /b 0

rem :tree_check <dir> <label> <commit> <tree>: HEAD, HEAD^{tree}, clean status --ignored
:tree_check
if not exist "%~1\.git\" echo REFUSED: %~2 checkout missing& exit /b 1
"%LB_GIT%" %LB_GITC% -C "%~1" rev-parse HEAD > "%LB_SCR%" || (echo REFUSED: %~2 rev-parse HEAD failed& exit /b 1)
set "LB_H="
set /p LB_H=<"%LB_SCR%"
if not "%LB_H%"=="%~3" echo REFUSED: %~2 HEAD %LB_H% is not the pin %~3& exit /b 1
"%LB_GIT%" %LB_GITC% -C "%~1" rev-parse "HEAD^{tree}" > "%LB_SCR%" || (echo REFUSED: %~2 rev-parse tree failed& exit /b 1)
set "LB_H="
set /p LB_H=<"%LB_SCR%"
if not "%LB_H%"=="%~4" echo REFUSED: %~2 tree %LB_H% is not the pin %~4& exit /b 1
"%LB_GIT%" %LB_GITC% -C "%~1" status --porcelain --ignored > "%LB_SCR%" || (echo REFUSED: %~2 status failed& exit /b 1)
for %%s in ("%LB_SCR%") do if %%~zs gtr 0 echo REFUSED: %~2 working tree not clean& exit /b 1
del /q "%LB_SCR%"
echo CHECK %~2 HEAD %~3 tree %~4 clean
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
if "!LB_OK!"=="0" echo REFUSED: %LB_VAR% entry #!LB_N! is outside the pinned toolchain folders [R1-6]& endlocal & exit /b 1
goto :vl_next
:vl_done
if !LB_N! equ 0 echo REFUSED: %LB_VAR% is empty& endlocal & exit /b 1
echo CHECK %LB_VAR%: !LB_N! entries, all under the pinned roots
endlocal & exit /b 0

:vl_under
set "LB_R=!%~1!"
set "LB_REST=!LB_E:*%LB_R%=!"
if /i "!LB_R!!LB_REST!"=="!LB_E!" set "LB_OK=1"
exit /b 0

rem :cc <objdir> <name> <source> <flags>
:cc
echo STAMP %DATE% %TIME% cl %~2
echo CMD "%LB_CL%" %~4 /I"%LB_MH%\include" /Fo"%LB_OBJ%\%~1\%~2.obj" "%~3"
"%LB_CL%" %~4 /I"%LB_MH%\include" /Fo"%LB_OBJ%\%~1\%~2.obj" "%~3"
if errorlevel 1 echo FAILED: cl %~2& exit /b 1
exit /b 0
