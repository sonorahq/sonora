# Renders docs/PRIVACY.md as the RTF page the installer shows. sonora.iss runs this script while it
# compiles, with Windows PowerShell since every Windows has it. It calls .NET instead of cmdlets
# because PowerShell 7 hands its own module path to whatever it starts, and Windows PowerShell
# cannot load its cmdlets from there. Keep this file ASCII, which Windows PowerShell assumes.
param([Parameter(Mandatory)][string]$Output)

$ErrorActionPreference = "Stop"
$policy = [IO.Path]::GetFullPath([IO.Path]::Combine($PSScriptRoot, "../../docs/PRIVACY.md"))
$address = [uri]"https://github.com/sonorahq/sonora/blob/main/docs/PRIVACY.md"

# Escapes text for RTF, which is ASCII and spells everything else as signed UTF-16 units.
function Escape([string]$text) {
    $escaped = [Text.StringBuilder]::new()
    foreach ($char in $text.ToCharArray()) {
        $code = [int]$char
        $unit = if ($code -gt 32767) { $code - 65536 } else { $code }
        if ("\{}".IndexOf($char) -ge 0) { [void]$escaped.Append("\").Append($char) }
        elseif ($code -lt 128) { [void]$escaped.Append($char) }
        else { [void]$escaped.Append("\u").Append($unit).Append("?") }
    }
    $escaped.ToString()
}

# Renders the inline Markdown of one block. A link becomes its text and its full address, because
# the installer's text box only makes addresses it can see clickable.
function Inline([string]$text) {
    $pattern = '`(?<code>[^`]+)`|\[(?<label>[^\]]+)\]\((?<link>[^)\s]+)\)|<(?<bare>https?://[^>]+)>|\*\*(?<bold>.+?)\*\*|\*(?<italic>[^*\s][^*]*)\*'
    $rtf = ""
    $end = 0
    foreach ($match in [regex]::Matches($text, $pattern)) {
        $rtf += Escape $text.Substring($end, $match.Index - $end)
        $end = $match.Index + $match.Length
        $group = $match.Groups
        if ($group["code"].Success) { $rtf += "{\f1 " + (Escape $group["code"].Value) + "}" }
        elseif ($group["bare"].Success) { $rtf += Escape $group["bare"].Value }
        elseif ($group["bold"].Success) { $rtf += "{\b " + (Inline $group["bold"].Value) + "}" }
        elseif ($group["italic"].Success) { $rtf += "{\i " + (Inline $group["italic"].Value) + "}" }
        else {
            $label = $group["label"].Value
            $link = [uri]::new($address, $group["link"].Value).AbsoluteUri
            $rtf += Inline $label
            if ($link.TrimEnd("/") -ne $label.TrimEnd("/") -and $link -ne "mailto:$label") { $rtf += Escape " ($link)" }
        }
    }
    $rtf + (Escape $text.Substring($end))
}

# Every block is its paragraph formatting and its text. A line that starts no block of its own
# continues the one above.
$blocks = [Collections.Generic.List[object]]::new()
$open = $false
$number = 0
foreach ($line in [IO.File]::ReadAllLines($policy, [Text.Encoding]::UTF8)) {
    $number++
    if ($line -match '^\s*$') { $open = $false }
    elseif ($line -match '^\s*(\||>|```|~~~|<(?!https?:)|!\[)') { throw "$policy line ${number}: the installer page cannot show this Markdown: $line" }
    elseif ($line -match '^(#{1,6})\s+(.+?)[\s#]*$') {
        $format = if ($Matches[1].Length -eq 1) { "\sa120\b\fs28 " } else { "\sb160\sa60\keepn\b\fs22 " }
        $blocks.Add(@{ Heading = $true; Format = $format; Text = $Matches[2] })
        $open = $false
    }
    elseif ($line -match '^\s*([-*+]|\d+[.)])\s+(.+)$') {
        $marker = if ("-*+".Contains($Matches[1])) { "\bullet" } else { $Matches[1] }
        $blocks.Add(@{ Heading = $false; Format = "\fi-240\li360\tx360\sa60\fs18 $marker\tab "; Text = $Matches[2].Trim() })
        $open = $true
    }
    elseif ($open) { $blocks[$blocks.Count - 1].Text += " " + $line.Trim() }
    else {
        $blocks.Add(@{ Heading = $false; Format = "\sa120\fs18 "; Text = $line.Trim() })
        $open = $true
    }
}
if (-not $blocks.Where({ -not $_.Heading })) { throw "$policy has no text" }

$rtf = [Text.StringBuilder]::new("{\rtf1\ansi\deff0{\fonttbl{\f0\fswiss Segoe UI;}{\f1\fmodern Consolas;}}`r`n")
foreach ($block in $blocks) {
    [void]$rtf.Append("{\pard").Append($block.Format).Append((Inline $block.Text)).Append("\par}`r`n")
}
[void]$rtf.Append("}")

$Output = [IO.Path]::GetFullPath($Output)
[void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($Output))
[IO.File]::WriteAllText($Output, $rtf.ToString(), [Text.Encoding]::ASCII)
