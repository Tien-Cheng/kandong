# Looks text up in real apps with real keys: does right Ctrl read the selection, does the panel take the
# keyboard, can UI Automation read each word, and does Esc give the keyboard back?
#
#   pwsh windows/tests/apps.ps1 -Out <folder> [-Only Notepad,Edge]
#
# It opens documents and browser profiles of its own, and checks its window is in front before each key.
param([Parameter(Mandatory)][string]$Out, [string[]]$Only, [string]$Exe = "$PSScriptRoot/../../target/release/kandong.exe")
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing, System.Windows.Forms
Add-Type @'
using System; using System.Text; using System.Runtime.InteropServices; using System.Collections.Generic;
public static class Win {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] struct KEY { public ushort vk, scan; public uint flags, time; public IntPtr extra; }
  [StructLayout(LayoutKind.Sequential)] struct MOUSE { public int dx, dy; public uint data, flags, time; public IntPtr extra; }
  [StructLayout(LayoutKind.Explicit)] struct U { [FieldOffset(0)] public KEY k; [FieldOffset(0)] public MOUSE m; }
  [StructLayout(LayoutKind.Sequential)] struct INPUT { public uint type; public U u; }
  [DllImport("user32.dll")] static extern uint SendInput(uint n, INPUT[] i, int size);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr w);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr w, out RECT r);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr w);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr w, out uint p);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr w, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern uint GetClipboardSequenceNumber();
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr c);
  [DllImport("user32.dll")] static extern bool EnumWindows(Each e, IntPtr l); delegate bool Each(IntPtr w, IntPtr l);
  public static string Title(IntPtr w) { var s = new StringBuilder(400); GetWindowText(w, s, 400); return s.ToString(); }
  public static bool Owns(int process, IntPtr w) { uint p; GetWindowThreadProcessId(w, out p); return process == 0 || p == process; }
  public static List<IntPtr> Windows() { var l = new List<IntPtr>(); EnumWindows((w, _) => { if (IsWindowVisible(w)) l.Add(w); return true; }, IntPtr.Zero); return l; }
  static INPUT Key(ushort vk, bool up) { var i = new INPUT { type = 1 }; i.u.k = new KEY { vk = vk, flags = (up ? 2u : 0) | (vk == 0xA3 || (vk >= 0x25 && vk <= 0x28) ? 1u : 0) }; return i; }
  public static void Press(params ushort[] keys) {
    foreach (var k in keys) { SendInput(1, new[] { Key(k, false) }, Marshal.SizeOf(typeof(INPUT))); System.Threading.Thread.Sleep(25); }
    Array.Reverse(keys);
    foreach (var k in keys) { SendInput(1, new[] { Key(k, true) }, Marshal.SizeOf(typeof(INPUT))); System.Threading.Thread.Sleep(15); }
  }
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
  static void Mouse(uint flags) { var i = new INPUT { type = 0 }; i.u.m = new MOUSE { flags = flags }; SendInput(1, new[] { i }, Marshal.SizeOf(typeof(INPUT))); System.Threading.Thread.Sleep(60); }
  public static void Drag(int x, int y, int toX, int toY, bool twice) { SetCursorPos(x, y); Mouse(1); if (twice) { Mouse(2); Mouse(4); } Mouse(2); for (int n = 1; n <= 12; n++) { SetCursorPos(x + (toX - x) * n / 12, y + (toY - y) * n / 12); Mouse(1); } Mouse(4); }
  public static bool Front(IntPtr w) { SendInput(1, new INPUT[] { new INPUT { type = 0 } }, Marshal.SizeOf(typeof(INPUT))); SetForegroundWindow(w); System.Threading.Thread.Sleep(250); return GetForegroundWindow() == w; }
}
'@
[void][Win]::SetProcessDpiAwarenessContext([IntPtr]-4)
$text = '上次的钱我还没还你，你别着急。'
$mark = 'kandong-trial'
$Out = (New-Item -ItemType Directory -Force $Out).FullName
$work = (New-Item -ItemType Directory -Force (Join-Path $Out "work-$PID")).FullName
$Ctrl, $Shift, $A, $S, $E, $Esc, $Right, $RCtrl = 0x11, 0x10, 0x41, 0x53, 0x45, 0x1B, 0x27, 0xA3
Set-Content "$work/$mark.txt" $text -Encoding utf8 -NoNewline
Set-Content "$work/$mark.html" "<!doctype html><meta charset=utf-8><title>$mark</title><body style='font:24px sans-serif;margin:80px'><p>$text</p>" -Encoding utf8

Set-Content "$work/terminal.ps1" "Clear-Host; Write-Host '$text'; Start-Sleep 25" -Encoding utf8

function Wait-For([scriptblock]$test, [double]$seconds) {
    $end = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $end) { $found = & $test; if ($found) { return $found }; Start-Sleep -Milliseconds 60 }
}
function Find-Window([string]$title, [int]$process = 0) {
    [Win]::Windows() | Where-Object { [Win]::Title($_) -like $title -and [Win]::Owns($process, $_) } | Select-Object -First 1
}
function Get-Front { $w = [Win]::GetForegroundWindow(); (Get-Process | Where-Object { [Win]::Owns($_.Id, $w) -and $_.Id } | Select-Object -First 1).ProcessName }
function Send-Keys([IntPtr]$to, [uint16[]]$keys) {
    if ([Win]::GetForegroundWindow() -ne $to) { throw "another window is in front: no key sent" }
    [Win]::Press($keys)
}
function Get-Names([IntPtr]$window) {
    $root = [Windows.Automation.AutomationElement]::FromHandle($window)
    $root.FindAll('Descendants', [Windows.Automation.Condition]::TrueCondition) | ForEach-Object { $_.Current.Name } | Where-Object { $_ }
}

$edge = "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe"
$zen = Get-ChildItem "$env:ProgramFiles\Zen Browser\zen.exe" -ErrorAction Ignore | Select-Object -First 1 -Expand FullName
$code = "$env:LOCALAPPDATA\Programs\Microsoft VS Code\Code.exe"
$quiet = '--no-first-run', '--no-default-browser-check', '--disable-sync'
# Each opens its text and returns what closes it; `keys` select the text.
$apps = [ordered]@{
    Notepad    = @{ open = { Start-Process "$env:WINDIR\System32\notepad.exe" "`"$work\$mark.txt`"" }; keys = $Ctrl, $A }
    NotepadPP  = @{ open = { Start-Process "$env:ProgramFiles\Notepad++\notepad++.exe" '-multiInst', '-nosession', '-noPlugin', "`"$work\$mark.txt`"" }; keys = $Ctrl, $A }
    Edge       = @{ open = { Start-Process $edge ($quiet + "--user-data-dir=`"$work\edge`"", '--new-window', "`"$work\$mark.html`"") }; keys = $Ctrl, $A; wait = 3 }
    EdgePDF    = @{ open = {
            Start-Process $edge ($quiet + '--headless', "--user-data-dir=`"$work\print`"", "--print-to-pdf=`"$work\$mark.pdf`"", '--no-pdf-header-footer', "`"$work\$mark.html`"") -Wait
            Start-Process $edge ($quiet + "--user-data-dir=`"$work\edgepdf`"", '--new-window', "`"$work\$mark.pdf`"")
        }; wait = 9; drag = 565, 262, 925, 264 }
    Zen        = @{ open = { New-Item -ItemType Directory -Force "$work\zen" | Out-Null; Start-Process $zen '-no-remote', '-profile', "`"$work\zen`"", "`"$work\$mark.html`"" }; keys = $Ctrl, $A; wait = 5 }
    VSCode     = @{ open = { Start-Process $code "--user-data-dir=`"$work\code`"", "--extensions-dir=`"$work\extensions`"", '--skip-welcome', '--skip-release-notes', '--disable-workspace-trust', '-n', "`"$work\$mark.txt`"" }; keys = $Ctrl, $A; wait = 5 }
    Terminal   = @{ open = { Start-Process wt '-w', 'new', '--title', $mark, '--suppressApplicationTitle', 'pwsh', '-NoProfile', '-File', "`"$work\terminal.ps1`"" }; wait = 2; drag = 26, 60, 300, 60 }
    Word       = @{ office = 'Word.Application'; open = {
            $script:office = New-Object -ComObject Word.Application; $office.Visible = $true; $d = $office.Documents.Add()
            $office.ActiveWindow.Caption = $mark; $office.Selection.TypeText($text); $office.Selection.WholeStory()
        }; wait = 1 }
    Excel      = @{ office = 'Excel.Application'; open = {
            $script:office = New-Object -ComObject Excel.Application; $office.Visible = $true; $d = $office.Workbooks.Add()
            $office.Caption = $mark; $office.ActiveSheet.Range('C5').Value2 = $text; $office.ActiveSheet.Range('C5').Select() | Out-Null
        }; wait = 1 }
    PowerPoint = @{ office = 'PowerPoint.Application'; open = {
            $script:office = New-Object -ComObject PowerPoint.Application; $d = $office.Presentations.Add(-1); $slide = $d.Slides.Add(1, 2)
            $slide.Shapes(1).TextFrame.TextRange.Text = $text; $office.ActiveWindow.Activate(); $slide.Shapes(1).Select()
        }; title = 'Presentation*PowerPoint*'; keys = @(0x71); then = $Ctrl, $A; wait = 2 }
}
if ($Only) { @($apps.Keys) | Where-Object { $_ -notin $Only } | ForEach-Object { $apps.Remove($_) } }

$log = "$Out\kandong-$(@($apps.Keys)[0]).log"
$kandong = Start-Process (Resolve-Path $Exe) -PassThru -RedirectStandardError $log -RedirectStandardOutput "$Out\kandong.out"
Start-Sleep 2
$results = foreach ($name in $apps.Keys) {
    $app = $apps[$name]
    $row = [ordered]@{ App = $name; Read = ''; Again = ''; Text = $false; Panel = $false; Keyboard = $false; Words = $false; Back = $false; Clipboard = $false; Milliseconds = 0; Note = '' }
    $window = $null; $script:office = $null
    try {
        $before = [Win]::Windows()
        $offices = @(Get-Process WINWORD, EXCEL, POWERPNT -ErrorAction Ignore).Id
        & $app.open
        $title = $app.title ?? "*$mark*"
        $window = Wait-For { [Win]::Windows() | Where-Object { [Win]::Title($_) -like $title -and $_ -notin $before -or ($name -eq 'Notepad' -and [Win]::Title($_) -like $title) } | Select-Object -First 1 } 20
        if (-not $window) { throw 'its window never opened' }
        Start-Sleep ($app.wait ?? 1)
        if (-not [Win]::Front($window)) { throw "couldn't bring it to the front: $(Get-Front) has it" }
        if ($app.drag) {
            $r = [Win+RECT]::new(); [void][Win]::GetWindowRect($window, [ref]$r); $d = $app.drag
            [Win]::Drag($r.L + $d[0], $r.T + $d[1], $r.L + $d[2], $r.T + $d[3], $name -eq 'Terminal'); Start-Sleep -Milliseconds 400
        }
        if ($app['keys']) { Send-Keys $window $app['keys']; Start-Sleep -Milliseconds 400 }
        if ($app['then']) { Send-Keys $window $app['then']; Start-Sleep -Milliseconds 400 }
        $r = [Win+RECT]::new(); [void][Win]::GetWindowRect($window, [ref]$r)
        $p = [Drawing.Bitmap]::new($r.R - $r.L, [Math]::Min(420, $r.B - $r.T)); $g = [Drawing.Graphics]::FromImage($p)
        $g.CopyFromScreen($r.L, $r.T, 0, 0, $p.Size); $p.Save("$Out\$name-before.png"); $g.Dispose(); $p.Dispose()
        $clipboard = Get-Clipboard -Raw
        $lines = @(Get-Content $log -ErrorAction Ignore).Count
        $start = Get-Date
        Send-Keys $window $RCtrl
        $panel = Wait-For { $w = Find-Window 'Kandong' $kandong.Id; if ($w) { $r = [Win+RECT]::new(); [void][Win]::GetWindowRect($w, [ref]$r); if ($r.L -gt -30000) { $w } } } 4
        $row.Milliseconds = [int]((Get-Date) - $start).TotalMilliseconds
        $said = @(Get-Content $log)[$lines..999] -join ' '
        $row.Read = if ($said -match 'Some\((\w+)\)') { $Matches[1] } else { 'nothing' }
        if (-not $panel) { throw 'the panel never showed' }
        $row.Panel = $true
        Start-Sleep -Milliseconds 500
        $row.Keyboard = [Win]::GetForegroundWindow() -eq $panel
        $row.Clipboard = (Get-Clipboard -Raw) -ceq $clipboard
        $names = @(Get-Names $panel)
        $words = @($names | Where-Object { $_ -match '^\p{IsCJKUnifiedIdeographs}+, ' })
        $row.Text = ($words | ForEach-Object { ($_ -split ',')[0] }) -join '' -like '*上次的钱我还没还你你别着急*'
        $row.Words = [bool]($words -match '^还, hái') -and [bool]($words -match '^还, huán')
        if ($row.Keyboard) { Send-Keys $panel $Right; Send-Keys $panel $S; Start-Sleep -Milliseconds 400 }
        $r = [Win+RECT]::new(); [void][Win]::GetWindowRect($panel, [ref]$r)
        $picture = [Drawing.Bitmap]::new($r.R - $r.L, $r.B - $r.T); $g = [Drawing.Graphics]::FromImage($picture)
        $g.CopyFromScreen($r.L, $r.T, 0, 0, $picture.Size); $picture.Save("$Out\$name.png"); $g.Dispose(); $picture.Dispose()
        if ($row.Keyboard) { Send-Keys $panel $Esc; Start-Sleep -Milliseconds 200; Send-Keys $panel $Esc; Start-Sleep -Milliseconds 500 }
        $row.Back = [Win]::GetForegroundWindow() -eq $window
        $lines = @(Get-Content $log).Count; Send-Keys $window $RCtrl; Start-Sleep -Milliseconds 1200
        $row.Again = if ((@(Get-Content $log)[$lines..999] -join ' ') -match 'Some\((\w+)\)') { $Matches[1] } else { 'nothing' }
        Send-Keys (Find-Window 'Kandong' $kandong.Id) $Esc; Start-Sleep -Milliseconds 300
    } catch { $row.Note = "$_" }
    finally {
        if ($script:office) {
            try { foreach ($d in @($office.Documents) + @($office.Workbooks) + @($office.Presentations)) { if ($d) { $d.Saved = $true } }; $office.DisplayAlerts = 0 } catch {}
            try { if ($name -eq 'Word') { $office.Quit(0) } else { $office.Quit() } } catch {}
            [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($office)
        } elseif ($window -and $name -eq 'Notepad') {
            # Notepad keeps the user's other tabs in the same window, so only ours is closed.
            if ([Win]::Front($window) -and [Win]::Title($window) -like "*$mark*") { Send-Keys $window $Ctrl, 0x57 }
        } elseif ($window) {
            [void][Windows.Automation.AutomationElement]::FromHandle($window).GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close()
        }
        Start-Sleep -Milliseconds 700
        # What didn't close when asked: only what runs on this test's own folder, or Office it started.
        Get-CimInstance Win32_Process | Where-Object { $_.ProcessId -ne $PID -and "$($_.CommandLine)".Contains($work) -or ($app.office -and $_.Name -match '^(WINWORD|EXCEL|POWERPNT)\.EXE$' -and $_.ProcessId -notin $offices -and $_.CommandLine -match '-Embedding') } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction Ignore }
    }
    Write-Host (($row.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join '  ')
    [pscustomobject]$row
}
Stop-Process $kandong -ErrorAction Ignore
$results | Format-Table -AutoSize | Out-String -Width 220
$results | ConvertTo-Json | Set-Content "$Out\results.json"
