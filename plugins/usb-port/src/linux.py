"""Operating-system adapter for physical ports, safe unmount, and USB/IP."""

import json
import os
import pathlib
import re
import subprocess
import sys

USB = pathlib.Path("/sys/bus/usb/devices")
USBIP = "/usr/sbin/usbip"
BACKEND_PORT = "3241"


def read(path, default=""):
    try:
        return path.read_text().strip()
    except FileNotFoundError:
        return default


def ports():
    by_socket = {}
    for hub in USB.iterdir():
        if not (hub / "maxchild").exists() or "vhci_hcd" in str(hub.resolve()):
            continue
        num = read(hub / "busnum")
        root = USB / ("usb" + num)
        path = read(hub / "devpath")
        for p in hub.glob("*:*/*-port[0-9]*"):
            port = p.name.rsplit("-port", 1)[-1]
            if not port.isdigit() or read(p / "connect_type") == "not used":
                continue
            chain = port if path == "0" else path + "." + port
            bus = num + "-" + chain
            # PCI topology survives USB bus renumbering. Prefer the USB2 companion
            # as the canonical physical connector for a dual-speed socket.
            identity = (
                root.resolve().parent.as_posix()
                + "/"
                + read(root / "speed")
                + "/"
                + chain
            )
            companion = p / "peer"
            if companion.is_symlink() and float(read(root / "speed", "0")) > 480:
                other = companion.resolve()
                c = re.fullmatch(r"(?:usb(\d+)|(\d+)-([\d.]+))-port(\d+)", other.name)
                if c:
                    companion_root = USB / ("usb" + (c[1] or c[2]))
                    identity = (
                        companion_root.resolve().parent.as_posix()
                        + "/"
                        + read(companion_root / "speed")
                        + "/"
                        + ((c[3] + ".") if c[3] else "")
                        + c[4]
                    )
            row = by_socket.setdefault(
                identity,
                dict(id=identity, label="USB " + num + " · port " + chain, device=None),
            )
            dev = USB / bus
            if dev.exists():
                classes = [read(i / "bInterfaceClass") for i in dev.glob("*:*")]
                row["device"] = dict(
                    bus=bus,
                    name=read(dev / "product")
                    or read(dev / "idVendor") + ":" + read(dev / "idProduct"),
                    stamp=read(dev / "devnum")
                    + ":"
                    + read(dev / "idVendor")
                    + ":"
                    + read(dev / "idProduct"),
                    storage=read(dev / "bDeviceClass") == "08"
                    or "08" in classes
                    or not classes,
                    hub=read(dev / "bDeviceClass") == "09" or "09" in classes,
                )
    return sorted(by_socket.values(), key=lambda r: r["id"])


def root(args, capture=False):
    # The UI stays unprivileged. Only the individual driver operation elevates.
    if os.geteuid() == 0:
        prefix = []
    elif (
        subprocess.run(
            ["sudo", "-n", "-l", *args],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        ).returncode
        == 0
    ):
        prefix = ["sudo", "-n"]
    else:
        prefix = ["pkexec"]
    return subprocess.run(
        prefix + args,
        check=True,
        text=True,
        stdout=subprocess.PIPE if capture else None,
    ).stdout


def unmount(bus):
    device = (USB / bus).resolve(strict=True)
    listing = json.loads(
        subprocess.check_output(
            ["lsblk", "--json", "--paths", "-o", "KNAME,NAME,MOUNTPOINTS,TYPE"]
        )
    )

    def visit(row):
        sysdev = pathlib.Path("/sys/class/block", pathlib.Path(row["kname"]).name)
        if device in sysdev.resolve().parents:
            if any((sysdev / "holders").iterdir()):
                raise ValueError("Drive is in use by a mapped or encrypted volume")
            mounts = list(filter(None, row["mountpoints"] or []))
            if "[SWAP]" in mounts or "/" in mounts:
                raise ValueError("Drive is in use by the operating system")
            if mounts:
                root(["/usr/bin/udisksctl", "unmount", "-b", row["name"]])
        for child in row.get("children", []):
            visit(child)

    for row in listing["blockdevices"]:
        visit(row)


# Keep whole-disk claims through the USB driver handoff. The kernel rejects a
# claim while any partition is mounted, including mounts in another namespace.
# Raw block I/O can use ordinary file handles, so check those separately.
STORAGE_TRANSITION = r"""
import os, pathlib, stat, subprocess, sys
bus, stamp, op, target = sys.argv[1:]
device = (pathlib.Path('/sys/bus/usb/devices') / bus).resolve(strict=True)
def generation():
    return ':'.join((device / k).read_text().strip() for k in ('devnum', 'idVendor', 'idProduct'))
if generation() != stamp:
    sys.exit('The USB device changed before safe release')
blocks = [b for b in pathlib.Path('/sys/class/block').iterdir() if device in b.resolve().parents]
numbers = {(pathlib.Path('/dev') / b.name).stat().st_rdev for b in blocks}
handles = []
try:
    for b in blocks:
        if not (b / 'partition').exists():
            handles.append(os.open('/dev/' + b.name, os.O_RDONLY | os.O_EXCL | os.O_NONBLOCK))
    for proc in pathlib.Path('/proc').glob('[0-9]*'):
        if proc.name == str(os.getpid()):
            continue
        for fd in (proc / 'fd').glob('*'):
            try:
                info = fd.stat()
            except (FileNotFoundError, ProcessLookupError):
                continue
            if stat.S_ISBLK(info.st_mode) and info.st_rdev in numbers:
                sys.exit('Drive is busy with direct disk access')
    for fd in handles:
        os.fsync(fd)
    if generation() != stamp:
        sys.exit('The USB device changed before safe release')
    if op == 'bind' and target == bus:
        subprocess.run(['/usr/sbin/usbip', 'bind', '-b', bus], check=True)
    elif op == 'detach' and target.isdecimal():
        subprocess.run(['/usr/sbin/usbip', 'detach', '-p', target], check=True)
    else:
        sys.exit('Invalid storage transition')
finally:
    for fd in handles:
        os.close(fd)
"""


def storage_transition(bus, stamp, op, target):
    root(["/usr/bin/python3", "-I", "-c", STORAGE_TRANSITION, bus, stamp, op, target])


def check_backend():
    unit = "mickey-usb-loopback.service"
    if subprocess.run(["systemctl", "is-active", "--quiet", unit]).returncode:
        raise ValueError("Use Set up USB drivers on this PC first")
    # All usbipd instances see every device bound to the kernel host driver.
    for proc in pathlib.Path("/proc").glob("[0-9]*"):
        try:
            if read(proc / "comm") == "usbipd" and unit not in read(proc / "cgroup"):
                raise ValueError("Stop the other USB/IP server before sharing a port")
        except (FileNotFoundError, ProcessLookupError, PermissionError):
            continue


def imported(port, bus):
    # Linux usbip records the remote port and bus in its vhci state file.
    text = root([USBIP, "port"], capture=True)
    for m in re.finditer(
        r"^Port (\d+):[^\n]*\n(?:(?!^Port ).)*?^\s*([^\s]+) -> usbip://127\.0\.0\.1:(\d+)/([^\s]+)",
        text,
        re.M | re.S,
    ):
        if m[3] == port and m[4] == bus:
            return int(m[1]), m[2]
    raise ValueError("Could not identify the imported USB device; ownership was kept")


def main():
    op, *args = sys.argv[1:]
    if op == "ports":
        print(json.dumps(ports()))
        return
    if op == "ready":
        if not os.path.isfile(USBIP) or not list(
            pathlib.Path("/sys/devices/platform").glob("vhci_hcd*")
        ):
            raise ValueError(
                "Install usbip and use Set up USB drivers on this PC first"
            )
        return
    if op == "prepare":
        if not os.path.isfile(USBIP):
            raise ValueError("Install the usbip package first")
        if args == ["receive"]:
            root(["/usr/sbin/modprobe", "vhci-hcd"])
            return
        root(["/usr/sbin/modprobe", "usbip-host"])
        if subprocess.run(
            ["systemctl", "is-active", "--quiet", "mickey-usb-loopback.service"]
        ).returncode:
            root(
                [
                    "/usr/bin/systemd-run",
                    "--collect",
                    "--unit=mickey-usb-loopback",
                    "--property=IPAddressDeny=any",
                    "--property=IPAddressAllow=localhost",
                    "--",
                    "/usr/sbin/usbipd",
                    "-4",
                    "-t",
                    BACKEND_PORT,
                ]
            )
        subprocess.run(
            ["systemctl", "is-active", "--quiet", "mickey-usb-loopback.service"],
            check=True,
        )
        return
    if op in ["bind", "unbind"]:
        ident, bus, stamp = args
        dev = next((r["device"] for r in ports() if r["id"] == ident), None)
        if not dev or dev["bus"] != bus or dev["stamp"] != stamp:
            if op == "unbind":
                return
            raise ValueError("Device changed before sharing")
        if op == "bind":
            if dev["hub"]:
                raise ValueError("Choose an individual port on this hub")
            check_backend()
            if (USB / bus / "driver").resolve().name == "usbip-host":
                raise ValueError("This device is already exported")
            if dev["storage"]:
                unmount(bus)
                storage_transition(bus, stamp, "bind", bus)
                return
        elif (USB / bus / "driver").resolve().name != "usbip-host":
            return
        root([USBIP, op, "-b", bus])
        return
    port, bus = args
    if not port.isdigit() or not re.fullmatch(r"[0-9]+-[0-9.]+", bus):
        raise ValueError("Invalid USB location")
    if op == "attach":
        root([USBIP, "-t", port, "attach", "-r", "127.0.0.1", "-b", bus])
    elif op in ["release", "release-storage"]:
        slot, local = imported(port, bus)
        if op == "release-storage":
            stamp = ":".join(
                read(USB / local / k) for k in ("devnum", "idVendor", "idProduct")
            )
            unmount(local)
        if imported(port, bus) != (slot, local):
            raise ValueError("The imported USB slot changed before release")
        if op == "release-storage":
            storage_transition(local, stamp, "detach", str(slot))
        else:
            root([USBIP, "detach", "-p", str(slot)])
    else:
        raise ValueError("Unknown operation")


try:
    main()
except subprocess.CalledProcessError as e:
    sys.exit(f"USB operation failed (exit {e.returncode})")
except Exception as e:
    sys.exit(str(e))
