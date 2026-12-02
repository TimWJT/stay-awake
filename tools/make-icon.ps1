# Draws assets/app.ico (an amber sun). Only needed if the icon changes.
Add-Type -AssemblyName System.Drawing
$assets = Join-Path (Split-Path $PSScriptRoot) 'assets'
New-Item -ItemType Directory -Force $assets | Out-Null

$bmp = New-Object System.Drawing.Bitmap 256, 256
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.SmoothingMode = 'AntiAlias'
$amber = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 176, 32))
$pen = New-Object System.Drawing.Pen $amber, 24
$pen.StartCap = 'Round'
$pen.EndCap = 'Round'
$g.FillEllipse($amber, 72, 72, 112, 112)
0..7 | ForEach-Object {
    $a = $_ * [Math]::PI / 4
    $c = [Math]::Cos($a)
    $s = [Math]::Sin($a)
    $g.DrawLine($pen, [single](128 + $c * 88), [single](128 + $s * 88), [single](128 + $c * 112), [single](128 + $s * 112))
}

$png = New-Object IO.MemoryStream
$bmp.Save($png, 'Png')
$data = $png.ToArray()
$w = New-Object IO.BinaryWriter ([IO.File]::Create((Join-Path $assets 'app.ico')))
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]1)
$w.Write([byte[]](0, 0, 0, 0)); $w.Write([uint16]1); $w.Write([uint16]32)
$w.Write([uint32]$data.Length); $w.Write([uint32]22); $w.Write($data)
$w.Close()
