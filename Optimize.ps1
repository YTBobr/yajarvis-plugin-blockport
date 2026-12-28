$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.IO.Compression.FileSystem
$instance=Join-Path $PSScriptRoot 'minecraft'
$pack=Join-Path $instance 'resourcepacks\CraftNet-Lite-local.zip'
$jar=Join-Path $env:APPDATA 'PrismLauncher\libraries\com\mojang\minecraft\1.12.2\minecraft-1.12.2-client.jar'
if(!(Test-Path -LiteralPath $jar)){throw 'Launch Java 1.12.2 once in Prism first.'}
$null=New-Item -ItemType Directory -Force -Path "$instance\resourcepacks"
$tmp="$pack.$([guid]::NewGuid()).tmp"
$src=[IO.Compression.ZipFile]::OpenRead($jar)
$dst=[IO.Compression.ZipFile]::Open($tmp,[IO.Compression.ZipArchiveMode]::Create)
$count=0
try{
 $w=[IO.StreamWriter]::new($dst.CreateEntry('pack.mcmeta').Open())
 $w.Write('{"pack":{"pack_format":3,"description":"CraftNet Lite 8x - local use"}}')
 $w.Dispose()
 foreach($entry in $src.Entries){
  if($entry.FullName -notmatch '^assets/minecraft/textures/(items|blocks|entity(?:/[a-z0-9_]+)*)/[a-z0-9_]+\.png(\.mcmeta)?$'){continue}
  $stream=$entry.Open()
  try{
   if($entry.FullName.EndsWith('.mcmeta')){
    $out=$dst.CreateEntry($entry.FullName).Open()
    try{$stream.CopyTo($out)}finally{$out.Dispose()}
    continue
   }
   $img=[Drawing.Bitmap]::new($stream)
   try{
    $entity=$entry.FullName -match "/textures/entity/"
    if($entity){
     if($img.Width -lt 32 -or $img.Height -lt 16 -or $img.Width % 2 -ne 0 -or $img.Height % 2 -ne 0){continue}
     $width=$img.Width/2;$h=$img.Height/2
    }else{
     if($img.Width -lt 16 -or $img.Height % $img.Width -ne 0){continue}
     $width=8;$h=8*$img.Height/$img.Width
    }
    $small=[Drawing.Bitmap]::new($width,$h)
    try{
     $g=[Drawing.Graphics]::FromImage($small)
     $g.InterpolationMode=[Drawing.Drawing2D.InterpolationMode]::NearestNeighbor
     $g.PixelOffsetMode=[Drawing.Drawing2D.PixelOffsetMode]::Half
     $g.DrawImage($img,0,0,$width,$h)
     $g.Dispose()
     if($img.Width -eq 16 -and !$entity){
      for($y=0;$y -lt $h;$y++){
       for($x=0;$x -lt 8;$x++){
        if($small.GetPixel($x,$y).A -gt 0){continue}
        foreach($k in 0..3){
         $color=$img.GetPixel(($x*2+($k%2)),($y*2+($k -shr 1)))
         if($color.A -gt 0){$small.SetPixel($x,$y,$color);break}
        }
       }
      }
     }
     $out=$dst.CreateEntry($entry.FullName).Open()
     try{$small.Save($out,[Drawing.Imaging.ImageFormat]::Png)}finally{$out.Dispose()}
     $count++
    }finally{$small.Dispose()}
   }finally{$img.Dispose()}
  }finally{$stream.Dispose()}
 }
}finally{$dst.Dispose();$src.Dispose()}
if($count -lt 1){throw 'No matching textures'}
Move-Item -LiteralPath $tmp -Destination $pack -Force
Write-Output "Optimized $count textures. Enable CraftNet-Lite-local.zip under Resource Packs."
