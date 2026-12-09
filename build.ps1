# 使用系统自带的 .NET Framework 4.x 编译器生成轻量单文件 EXE
$csc = "C:\Windows\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
if (-not (Test-Path $csc)) {
    Write-Error "未找到 csc.exe: $csc"
    exit 1
}

$outExe = Join-Path $PSScriptRoot "BrightnessStep1.exe"
$srcFile = Join-Path $PSScriptRoot "Program.cs"

& $csc /nologo /codepage:65001 /target:winexe /optimize+ /out:$outExe `
    /r:System.dll `
    /r:System.Drawing.dll `
    /r:System.Management.dll `
    /r:System.Windows.Forms.dll `
    $srcFile

if ($LASTEXITCODE -eq 0) {
    Write-Host "编译成功: $outExe" -ForegroundColor Green
} else {
    Write-Error "编译失败，退出码: $LASTEXITCODE"
    exit $LASTEXITCODE
}
