param([switch]$Uninstall)
$ErrorActionPreference='Stop'
$exe=Join-Path $PSScriptRoot 'Forma.exe'
if(!(Test-Path -LiteralPath $exe)){throw 'Forma.exe не найден'}
$reg=[Microsoft.Win32.Registry]::CurrentUser
$classes='Software\Classes'
$cap='Software\Forma\Capabilities'
$extensions='7z rar zip zipx tar gz tgz bz2 tbz2 xz txz zst tzst lzma lzh cab iso wim arj cpio deb rpm xar 001' -split ' '
function Write-FormaValue($path,$name,$value){
 $key=$reg.CreateSubKey($path)
 try{$key.SetValue($name,$value)}finally{$key.Close()}
}
function Register-FormaVerb($path,$caption,$arg){
 if($Uninstall){$reg.DeleteSubKeyTree($path,$false);return}
 Write-FormaValue $path '' $caption
 Write-FormaValue $path 'Icon' "$exe,0"
 Write-FormaValue $path 'MultiSelectModel' 'Single'
 Write-FormaValue "$path\command" '' ('"'+$exe+'" '+$arg+' "%1"')
}
$prog="$classes\Forma.Archive"
$app="$classes\Applications\Forma.exe"
if(!$Uninstall){
 Write-FormaValue $prog '' 'Архив Forma'
 Write-FormaValue "$prog\DefaultIcon" '' "$exe,0"
 Write-FormaValue $app 'FriendlyAppName' 'Forma'
 Write-FormaValue $cap 'ApplicationName' 'Forma'
 Write-FormaValue $cap 'ApplicationDescription' 'Просмотр, проверка и распаковка архивов'
 Write-FormaValue $cap 'ApplicationIcon' "$exe,0"
 Write-FormaValue 'Software\RegisteredApplications' 'Forma' $cap
 foreach($k in $app,$prog){Write-FormaValue "$k\shell\open\command" '' ('"'+$exe+'" "%1"')}
}else{
 foreach($k in $app,$prog,$cap){$reg.DeleteSubKeyTree($k,$false)}
 $key=$reg.OpenSubKey('Software\RegisteredApplications',$true)
 if($key){$key.DeleteValue('Forma',$false);$key.Close()}
}
foreach($ext in $extensions){
 $p="$classes\.$ext\OpenWithProgids"
 if(!$Uninstall){
 Write-FormaValue "$cap\FileAssociations" ".$ext" 'Forma.Archive'
 Write-FormaValue "$app\SupportedTypes" ".$ext" ''
 Write-FormaValue $p 'Forma.Archive' ''
 }else{
 $key=$reg.OpenSubKey($p,$true)
 if($key){$key.DeleteValue('Forma.Archive',$false);$key.Close()}
 }
 $base="$classes\SystemFileAssociations\.$ext\shell"
 Register-FormaVerb "$base\FormaExtract" 'Forma — извлечь в новую папку' '--extract'
 Register-FormaVerb "$base\FormaOpen" 'Открыть в Forma' ''
 Register-FormaVerb "$base\FormaTest" 'Forma — проверить архив' '--test'
}
foreach($type in '*','Directory'){Register-FormaVerb "$classes\$type\shell\FormaPack" 'Forma — создать архив…' '--pack'}
$ws=New-Object -ComObject WScript.Shell
foreach($folder in 'Programs','SendTo'){
 $lnk=Join-Path ([Environment]::GetFolderPath($folder)) 'Forma.lnk'
 if($Uninstall){if((Test-Path -LiteralPath $lnk) -and $ws.CreateShortcut($lnk).TargetPath -eq $exe){Remove-Item -LiteralPath $lnk};continue}
 $shortcut=$ws.CreateShortcut($lnk)
 $shortcut.TargetPath=$exe
 $shortcut.WorkingDirectory=$PSScriptRoot
 $shortcut.Arguments=if($folder -eq 'SendTo'){'--pack'}else{''}
 $shortcut.Save()
}
Add-Type -Name FormaShell -Namespace Forma -MemberDefinition '[System.Runtime.InteropServices.DllImport("shell32.dll")] public static extern void SHChangeNotify(int id, uint flags, System.IntPtr item1, System.IntPtr item2);'
[Forma.FormaShell]::SHChangeNotify(0x8000000,0,[IntPtr]::Zero,[IntPtr]::Zero)
if(!$Uninstall){
 foreach($ext in $extensions){
 if($reg.OpenSubKey("$classes\SystemFileAssociations\.$ext\shell\FormaExtract\command").GetValue('') -ne ('"'+$exe+'" --extract "%1"')){throw $ext}
 }
 "Verified $($extensions.Count) archive types"
}
