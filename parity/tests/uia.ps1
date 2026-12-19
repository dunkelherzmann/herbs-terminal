# Feature tests on Windows: reads the test copy's windows through UI Automation, the way a screen reader does, and
# prints them as JSON. Each element: control type, identifier, name, hover text, shortcut, enabled, toggle state,
# selected state, its place (rect: x, y, width, height in points from the top left of its window's drawing area, as
# the app's pointer and pictures count; a window's rect is that area), and for the terminal the text its Text pattern gives (and the text at its caret's line).
#
#   uia.ps1 -ProcessId <pid> [-Press <identifier>] [-Find <text>]
#
# -Find gives, for the terminal, the whole word around the last match of that text (foundWord).
# -Press toggles, selects or invokes the element with that identifier (or else that name) first, as an assistive tool would.
# Must run in the logged-in desktop session (the feature-test runner does).
param([Parameter(Mandatory)][int]$ProcessId, [string]$Press, [string]$Find)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$A = [System.Windows.Automation.AutomationElement]
# Found by handle: UI Automation's desktop lists only windows on the virtual desktop in use, and the tests run on
# their own desktop.
Add-Type @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class UiaTestWindows {
    delegate bool EnumProc(IntPtr hwnd, IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc proc, IntPtr data);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
    struct Point { public int X, Y; }
    struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr hwnd, ref Point point);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr hwnd, out Rect rect);
    [DllImport("user32.dll")] static extern uint GetDpiForWindow(IntPtr hwnd);
    // The window's drawing area (the part the app draws, under the system's title bar) on the screen, in pixels,
    // and its pixels per point: x, y, width, height, scale.
    public static double[] Client(IntPtr hwnd) {
        var origin = new Point(); ClientToScreen(hwnd, ref origin);
        Rect size; GetClientRect(hwnd, out size);
        uint dpi = GetDpiForWindow(hwnd);
        return new double[] { origin.X, origin.Y, size.Right - size.Left, size.Bottom - size.Top, dpi == 0 ? 1.0 : dpi / 96.0 };
    }
    public static IntPtr[] Of(uint process) {
        var found = new List<IntPtr>();
        EnumWindows((hwnd, data) => { uint pid; GetWindowThreadProcessId(hwnd, out pid); if (pid == process && IsWindowVisible(hwnd)) found.Add(hwnd); return true; }, IntPtr.Zero);
        return found.ToArray();
    }
}
'@
# The managed client has no FullDescription, where AccessKit puts a control's description (its hover text): read it
# through UI Automation's COM interface, by identifier.
Add-Type @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
[ComImport, Guid("352ffba8-0973-437c-a61f-f64cafd81df9"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
public interface IUiaCondition {}
[ComImport, Guid("14314595-b4bc-4055-95f2-58f2e42c9855"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
public interface IUiaElementArray { int Length { get; } IUiaElement GetElement(int index); }
[ComImport, Guid("d22108aa-8ac5-49a5-837b-37bbb3d7591e"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
public interface IUiaElement {
    void SetFocus(); void GetRuntimeId(); void FindFirst();
    IUiaElementArray FindAll(int scope, IUiaCondition condition);
    void FindFirstBuildCache(); void FindAllBuildCache(); void BuildUpdatedCache();
    [return: MarshalAs(UnmanagedType.Struct)] object GetCurrentPropertyValue(int property);
}
[ComImport, Guid("30cbe57d-d9d0-452a-ab13-7ac5ac4825ee"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
public interface IUia {
    void CompareElements(); void CompareRuntimeIds(); void GetRootElement();
    IUiaElement ElementFromHandle(IntPtr hwnd);
    void ElementFromPoint(); void GetFocusedElement(); void GetRootElementBuildCache(); void ElementFromHandleBuildCache();
    void ElementFromPointBuildCache(); void GetFocusedElementBuildCache(); void CreateTreeWalker(); void ControlViewWalker();
    void ContentViewWalker(); void RawViewWalker(); void RawViewCondition(); void ControlViewCondition();
    void ContentViewCondition(); void CreateCacheRequest();
    IUiaCondition CreateTrueCondition();
}
public static class UiaDescriptions {
    public static Dictionary<string, string> Of(IntPtr[] handles) {
        var found = new Dictionary<string, string>();
        var uia = (IUia)Activator.CreateInstance(Type.GetTypeFromCLSID(new Guid("ff48dba4-60ef-4201-aa87-54103eef594e")));
        var all = uia.CreateTrueCondition();
        foreach (var handle in handles) {
            var elements = uia.ElementFromHandle(handle).FindAll(4, all);
            for (int i = 0; i < elements.Length; i++) {
                var element = elements.GetElement(i);
                var id = element.GetCurrentPropertyValue(30011) as string;
                var description = element.GetCurrentPropertyValue(30159) as string;
                if (!string.IsNullOrEmpty(id) && !string.IsNullOrEmpty(description)) found[id] = description;
            }
        }
        return found;
    }
}
'@
$handles = [UiaTestWindows]::Of([uint32]$ProcessId)
$windows = @($handles | ForEach-Object { $A::FromHandle($_) })
$walker = [System.Windows.Automation.TreeWalker]::ControlViewWalker
if ($windows.Count -eq 0) {
    Write-Output (ConvertTo-Json -InputObject @{ error = "no visible window of process $ProcessId" } -Compress)
    exit 0
}

function Pattern($element, $pattern) {
    $value = $null
    if ($element.TryGetCurrentPattern($pattern, [ref]$value)) { return $value }
    return $null
}

if ($Press) {
    $byId = New-Object System.Windows.Automation.PropertyCondition($A::AutomationIdProperty, $Press)
    $target = $null
    foreach ($window in $windows) { if (-not $target) { $target = $window.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $byId) } }
    # A button without an identifier of its own is pressed by its name, as a screen reader user picks it.
    $byName = New-Object System.Windows.Automation.PropertyCondition($A::NameProperty, $Press)
    foreach ($window in $windows) { if (-not $target) { $target = $window.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $byName) } }
    if (-not $target) { Write-Output '{"error": "no such element"}'; exit 0 }
    $toggle = Pattern $target ([System.Windows.Automation.TogglePattern]::Pattern)
    $select = Pattern $target ([System.Windows.Automation.SelectionItemPattern]::Pattern)
    $invoke = Pattern $target ([System.Windows.Automation.InvokePattern]::Pattern)
    $expand = Pattern $target ([System.Windows.Automation.ExpandCollapsePattern]::Pattern)
    if ($toggle) { $toggle.Toggle() } elseif ($select) { $select.Select() } elseif ($invoke) { $invoke.Invoke() } elseif ($expand) { $expand.Expand() }
    else { Write-Output '{"error": "the element can''t be pressed"}'; exit 0 }
    Start-Sleep -Milliseconds 700
}

$descriptions = [UiaDescriptions]::Of($handles)
$nodes = New-Object System.Collections.Generic.List[object]
function Walk($element, [int]$depth, $client) {
    if ($depth -gt 30 -or $nodes.Count -ge 3000) { return }
    $current = $element.Current
    $node = [ordered]@{ role = ($current.ControlType.ProgrammaticName -replace '^ControlType\.', ''); depth = $depth }
    if ($current.AutomationId) { $node.identifier = $current.AutomationId }
    if ($current.Name) { $node.name = $current.Name }
    if ($current.HelpText) { $node.help = $current.HelpText }
    if ($current.AutomationId -and $descriptions.ContainsKey($current.AutomationId)) { $node.help = $descriptions[$current.AutomationId] }
    if ($current.AcceleratorKey) { $node.shortcut = $current.AcceleratorKey }
    $node.enabled = [bool]$current.IsEnabled
    if ($depth -eq 0) {
        $node.rect = @(0, 0, ($client[2] / $client[4]), ($client[3] / $client[4]))
    } else {
        $box = $current.BoundingRectangle
        if (-not $box.IsEmpty -and $box.Width -gt 0) {
            $node.rect = @((($box.X - $client[0]) / $client[4]), (($box.Y - $client[1]) / $client[4]), ($box.Width / $client[4]), ($box.Height / $client[4]))
        }
    }
    $toggle = Pattern $element ([System.Windows.Automation.TogglePattern]::Pattern)
    if ($toggle) { $node.toggle = [string]$toggle.Current.ToggleState }
    $select = Pattern $element ([System.Windows.Automation.SelectionItemPattern]::Pattern)
    if ($select) { $node.selected = [bool]$select.Current.IsSelected }
    $text = Pattern $element ([System.Windows.Automation.TextPattern]::Pattern)
    if ($text) {
        $node.text = $text.DocumentRange.GetText(-1)
        $caret = $text.GetSelection()
        if ($caret.Length -gt 0) {
            $line = $caret[0].Clone()
            $line.ExpandToEnclosingUnit([System.Windows.Automation.Text.TextUnit]::Line)
            $node.caretLine = $line.GetText(-1)
            if ($Find) {
                # AccessKit doesn't do FindText: find the text in the document and widen a range there by word,
                # as a screen reader moving through it does.
                $at = $node.text.LastIndexOf($Find)
                $word = $null
                if ($at -ge 0) {
                    $word = $text.DocumentRange.Clone()
                    $word.MoveEndpointByRange([System.Windows.Automation.Text.TextPatternRangeEndpoint]::End, $word, [System.Windows.Automation.Text.TextPatternRangeEndpoint]::Start)
                    [void]$word.Move([System.Windows.Automation.Text.TextUnit]::Character, $at)
                }
                if ($word) {
                    $word.ExpandToEnclosingUnit([System.Windows.Automation.Text.TextUnit]::Word)
                    $node.foundWord = $word.GetText(-1)
                }
            }
            $node.lineRects = $line.GetBoundingRectangles().Length
        }
    }
    $nodes.Add($node)
    $child = $walker.GetFirstChild($element)
    while ($child) {
        Walk $child ($depth + 1) $client
        $child = $walker.GetNextSibling($child)
    }
}
for ($i = 0; $i -lt $windows.Count; $i++) { Walk $windows[$i] 0 ([UiaTestWindows]::Client($handles[$i])) }
$array = [object[]]$nodes.ToArray()
if ($array.Length -eq 0) { "[]" } else { ConvertTo-Json -InputObject $array -Depth 4 -Compress }
