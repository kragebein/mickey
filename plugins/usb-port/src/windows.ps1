$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$arglist = @( (ConvertFrom-Json -InputObject $env:MICKEY_USB_ARGS) | ForEach-Object { $_ } )
$op = $arglist[0]
function Prop($id,$key) { (Get-PnpDeviceProperty -InstanceId $id -KeyName $key -ErrorAction SilentlyContinue).Data }
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
public class MickeyHub {
 [DllImport("cfgmgr32.dll",CharSet=CharSet.Unicode)] static extern int CM_Get_Device_Interface_List_SizeW(out uint len,ref Guid guid,string id,uint flags);
 [DllImport("cfgmgr32.dll",CharSet=CharSet.Unicode)] static extern int CM_Get_Device_Interface_ListW(ref Guid guid,string id,[Out] char[] buf,uint len,uint flags);
 [DllImport("kernel32.dll",CharSet=CharSet.Unicode,SetLastError=true)] static extern SafeFileHandle CreateFileW(string name,uint access,uint share,IntPtr sec,uint open,uint flags,IntPtr tmpl);
 [DllImport("kernel32.dll",SetLastError=true)] static extern bool DeviceIoControl(SafeFileHandle h,uint code,byte[] input,int ilen,[Out] byte[] output,int olen,out int count,IntPtr ov);
 public static int Ports(string id) {
  Guid g=new Guid("f18a0e88-c30c-11d0-8815-00a0c906bed8"); uint n;
  if(CM_Get_Device_Interface_List_SizeW(out n,ref g,id,0)!=0 || n<=1) return 0;
  char[] path=new char[n]; if(CM_Get_Device_Interface_ListW(ref g,id,path,n,0)!=0) return 0;
  using(var h=CreateFileW(new string(path).Split('\0')[0],0,3,IntPtr.Zero,3,0,IntPtr.Zero)) {
   // IOCTL_USB_GET_NODE_INFORMATION: USB_NODE_INFORMATION.NodeType = UsbHub (0).
   const uint getNodeInformation=0x220408;
   byte[] buf=new byte[512]; int count;
   if(h.IsInvalid || !DeviceIoControl(h,getNodeInformation,new byte[512],512,buf,512,out count,IntPtr.Zero) || count<7) return 0;
   return buf[6];
  }
 }
 [DllImport("cfgmgr32.dll",CharSet=CharSet.Unicode)] static extern int CM_Locate_DevNodeW(out uint node,string id,uint flags);
 [DllImport("cfgmgr32.dll",CharSet=CharSet.Unicode)] static extern int CM_Request_Device_EjectW(uint node,out uint veto,[Out] char[] name,uint len,uint flags);
 public static void Eject(string id) {
  uint node,veto; char[] reason=new char[256];
  if(CM_Locate_DevNodeW(out node,id,0)!=0) throw new Exception("Imported USB device is unavailable");
  int r=CM_Request_Device_EjectW(node,out veto,reason,256,0);
  if(r!=0) throw new Exception("Windows refused safe eject (veto "+veto+"): "+new string(reason).TrimEnd('\0'));
 }
}
'@
function Inventory {
 $devices = @(Get-PnpDevice -PresentOnly | Where-Object InstanceId -like 'USB\*')
 $attached = @{}
 $hubs = @()
 foreach ($d in $devices) {
  $paths = @(Prop $d.InstanceId 'DEVPKEY_Device_LocationPaths')
  if(!$paths -or !$paths[0]) {continue}
  $path=$paths[0]
  $service=Prop $d.InstanceId 'DEVPKEY_Device_Service'
  if($service -like '*hub*') {$hubs+=@(@{id=$d.InstanceId;path=$path;name=$d.FriendlyName})}
  if($path -match '#USB\(\d+\)$') {
   $location=Prop $d.InstanceId 'DEVPKEY_Device_LocationInfo'
   if($location -match 'Port_#(\d+)\.Hub_#(\d+)'){
    $bus=([int]$Matches[2]).ToString()+'-'+([int]$Matches[1]).ToString()
    $ids=@(Prop $d.InstanceId 'DEVPKEY_Device_CompatibleIds')
    # Composite and unclassified devices receive the storage limit too.
    $storage=[bool]($service -match 'USBSTOR|UASPStor|usbccgp' -or !$ids -or ($ids -like 'USB\Class_08*'))
    $name=if($d.FriendlyName){$d.FriendlyName}else{$d.InstanceId}
    $attached[$path]=@{bus=$bus;name=$name;stamp=$d.InstanceId;hub=[bool]($service -like '*hub*');storage=$storage}
   }
  }
 }
 $ports=@(foreach($hub in $hubs){
  $count=[MickeyHub]::Ports($hub.id)
  for($i=1;$i -le $count;$i++){
   $id=$hub.path+"#USB($i)"
   @{id=$id;label=($hub.name+" · "+$id);device=$attached[$id]}
  }
 })
 if(!$ports.Count){throw 'Windows returned no readable USB hub ports'}
 return $ports
}
function CheckReceiver {
 if(!(Test-Path (DeviceClient))){throw 'Install the usbip-win2 client and its UDE driver first'}
 & (DeviceClient) port | Out-Null
 if($LASTEXITCODE){throw 'The usbip-win2 virtual host controller is unavailable'}
}
function DeviceHost { Join-Path $env:ProgramFiles 'usbipd-win\usbipd.exe' }
function DeviceClient { Join-Path $env:ProgramFiles 'USBip\usbip.exe' }
function Admin($bin,$cli) {
 $p=Start-Process -FilePath $bin -ArgumentList $cli -Wait -PassThru -Verb RunAs -WindowStyle Hidden
 if($p.ExitCode -ne 0){throw "USB driver operation failed ($($p.ExitCode))"}
}
function ExportState($instance) {
 $state = & (DeviceHost) state
 if($LASTEXITCODE){throw 'Could not read usbipd-win state'}
 ($state | ConvertFrom-Json).Devices | Where-Object InstanceId -eq $instance
}
function ImportedPort($localPort,$bus) {
 $listing = & (DeviceClient) port
 if($LASTEXITCODE){throw 'Could not read imported USB ports'}
 $uri='usbip://127\.0\.0\.1:'+([regex]::Escape($localPort))+'/'+([regex]::Escape($bus))+'(?:\s|$)'
 foreach($block in (($listing -join "`n") -split '(?m)(?=^Port \d+:)')){
  if($block -match $uri -and $block -match '^Port (\d+):'){return [int]$Matches[1]}
 }
}
function ImportedNodes($port) {
 foreach($controller in Get-PnpDevice -PresentOnly -Class USB){
  if((Prop $controller.InstanceId 'DEVPKEY_Device_Service') -ne 'usbip2_ude'){continue}
  foreach($hub in @(Prop $controller.InstanceId 'DEVPKEY_Device_Children')){
   if(!$hub){continue}
   foreach($id in @(Prop $hub 'DEVPKEY_Device_Children')){
    if(!$id){continue}
    $location=Prop $id 'DEVPKEY_Device_LocationInfo'
    if($location -match '^Port_#(\d+)\.' -and [int]$Matches[1] -eq $port){$id}
   }
  }
 }
}
switch($op){
 'ready' {CheckReceiver}
 'ports' {ConvertTo-Json -InputObject @(Inventory) -Depth 5 -Compress}
 'prepare' {
  if($arglist[1] -eq 'receive'){
   CheckReceiver
  } else {
   if(!(Test-Path (DeviceHost))){throw 'Install usbipd-win first'}
   # Stop direct LAN access to the unauthenticated native server. Loopback remains local.
   Admin 'powershell.exe' '-NoProfile -Command "if (!(Get-NetFirewallRule -Name MickeyUSBLocalBackend -ErrorAction SilentlyContinue)) { New-NetFirewallRule -Name MickeyUSBLocalBackend -DisplayName MickeyUSBLocalBackend -Direction Inbound -Action Block -Protocol TCP -LocalPort 3240 -Profile Any -ErrorAction Stop }"'
  }
 }
 {$_ -in 'bind','unbind'} {
  $id,$bus,$stamp=$arglist[1..3]
  if($bus -notmatch '^\d+-\d+$'){throw 'Invalid bus'}
  $state = ExportState $stamp
  if($op -eq 'unbind'){
   if($state.PersistedGuid){Admin (DeviceHost) ("unbind --guid="+([Guid]$state.PersistedGuid).ToString())}
   break
  }
  if(!$state -or $state.BusId -ne $bus){throw 'Device changed before sharing'}
  if($state.PersistedGuid){throw 'Device already shared by another USB/IP setup'}
  $dev=@(Inventory | Where-Object id -eq $id)[0].device
  if(!$dev -or $dev.bus -ne $bus -or $dev.stamp -ne $stamp){throw 'Device changed before sharing'}
  if($dev.hub){throw 'Choose a downstream port on the hub'}
  $rule=Get-NetFirewallRule -PolicyStore ActiveStore -Name MickeyUSBLocalBackend -ErrorAction SilentlyContinue
  if(!$rule -or $rule.Enabled -ne 'True' -or $rule.Action -ne 'Block' -or $rule.Direction -ne 'Inbound'){throw 'Run Set up USB drivers first'}
  if(Get-NetFirewallProfile -PolicyStore ActiveStore | Where-Object Enabled -ne 'True'){throw 'Windows Firewall must be enabled to keep the USB/IP backend private'}
  # usbipd requests PnP removal at import time. Windows can veto a busy disk.
  Admin (DeviceHost) "$op --busid=$bus"
 }
 'attach' {
  $localPort=$arglist[1];$bus=$arglist[2]
  if($localPort -notmatch '^\d+$' -or $bus -notmatch '^\d+-[\d.]+$'){throw 'Invalid USB location'}
  & (DeviceClient) -t $localPort attach -r 127.0.0.1 -b $bus
  if($LASTEXITCODE){throw 'USB/IP attachment failed'}
 }
 {$_ -in 'release','release-storage'} {
  $localPort=$arglist[1];$bus=$arglist[2]
  $port=ImportedPort $localPort $bus
  if($null -eq $port){break}
  if($op -eq 'release-storage'){
   $nodes=@(ImportedNodes $port)
   if($nodes.Count -ne 1){throw 'Cannot identify the drive for safe eject. Safely eject it in Windows first.'}
   [MickeyHub]::Eject($nodes[0])
  }
  $remaining=ImportedPort $localPort $bus
  if($null -ne $remaining -and $remaining -eq $port){
   & (DeviceClient) detach -p $port
   if($LASTEXITCODE){throw 'Windows refused USB detach'}
  }
 }
 default {throw 'Unknown USB operation'}
}
