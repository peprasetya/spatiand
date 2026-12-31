spatiand-host — a Linux computer as one of your Spatiand machines
=================================================================

Spatiand is a 3D spatial desktop for XR glasses, on a Steam Deck, an XREAL Beam
Pro or a Mac. `spatiand-host` runs on another Linux computer of yours and makes
it part of that:

  * **Its applications open in the glasses**, each as a window of its own, not
    as a remote desktop: a browser, an editor, a game, with sound, keys, the
    pointer, the microphone and the controller.
  * **Your settings are the same everywhere.** The settings of Spatiand's
    applications and the list of your devices are kept in step between every
    machine that is paired, so a computer that is always on carries them from
    one to the next.

This file comes with the host's release (tools/make-host-release.sh makes it).

What you need
-------------

  * A 64-bit Intel or AMD computer (x86-64) with Linux and **glibc 2.35 or
    later**: Ubuntu 22.04, Debian 12, Fedora 36, any current Arch or openSUSE,
    SteamOS 3. Not Alpine (musl).
  * Your own account on it. The host runs as you, never as root.

That is all it takes to install, and to keep settings in step. **To show
applications** it also needs:

  * A GPU whose driver encodes HEVC or H.264 through VA-API: Intel and AMD with
    Mesa's drivers do. The host tries its encoder as it starts and takes H.264
    where the HEVC does not decode; `spatiand-host --check` says which it is. Some distributions leave the encoder out of Mesa for patent
    reasons (Fedora: install `mesa-va-drivers-freeworld` from RPM Fusion). An
    NVIDIA card on NVIDIA's own driver has no VA-API encoder, so such a
    computer keeps settings in step and shows no applications.
  * That your account may use that GPU whoever is logged in to the computer.
    Some systems let every account (Fedora). On others (Ubuntu, Debian) the GPU
    is for a group, `render`, and for whoever is logged in at the computer's own
    screen: a host there shows no applications while nobody is, unless you are
    in that group. To join it, once, with your password:

        sudo usermod -aG "$(stat -c %G /dev/dri/renderD128)" $USER

    Then restart the computer. A login keeps the groups it began with, and with
    `enable-linger`, below, the host's does not end when you log out.
  * PipeWire, for sound: 0.3.48, which Ubuntu 22.04 has, or later.
  * Xwayland, for applications that speak only X11.
  * Write access to `/dev/uinput`, for the controller to be a gamepad there: see
    "The controller", below.

The installer says which of these this computer has. A computer with none of
them — a server with no GPU — installs and runs the same.

Installing
----------

Unpack the folder anywhere and, in a terminal, as yourself:

    ./install.sh

It asks for no password. It copies the programs to
`~/.local/share/spatiand-host`, links `~/.local/bin/spatiand-host` to them,
says what this computer can do, and — where your account has systemd — starts
the host now and at every login. Then pair your device with it, once:

    spatiand-host --pair

It shows a code. In the glasses: the room's settings, "Remote computers", "Add
a computer", this computer's name or address, and the code. If a firewall is
on, let UDP port 47600 in.

On a computer that shows applications, "Host settings" is the first of them in
the glasses: add the programs installed there to its list with "Add installed".

To keep the host running when nobody is logged in to the computer — a server, a
machine in another room — once, with your password:

    sudo loginctl enable-linger $USER

And let your account use the GPU while nobody is, if this system does not: see
"What you need". `spatiand-host --check` says whether that is to be done here.

Sleep
-----

While a device is connected, a desktop here (GNOME, KDE) and the system itself
do not put the computer to sleep because nobody has touched its keyboard. The
screen still goes dark and locks as you have set it, and a computer that you put
to sleep yourself goes to sleep. With no device connected everything is as it
was: a computer that sleeps then cannot be reached from the glasses until
somebody wakes it, so set one that is to be there at any time not to sleep.

GNOME's login screen is an account of its own, which no program of yours can ask:
a computer that stands there with nobody logged in goes to sleep by that
account's own setting (`sleep-inactive-ac-type` in
`org.gnome.settings-daemon.plugins.power`), also while a device is connected.
GNOME's System Administration Guide says how a login screen's settings are
changed.

The controller
--------------

The controller in your hands is a gamepad for the applications here: the host
makes one, through `/dev/uinput`. Most systems keep that for root, or for whoever
is logged in at the computer's own screen. To let your account, whoever is logged
in, once, with your password:

    sudo groupadd --system spatiand-pad
    sudo usermod -aG spatiand-pad $USER
    printf '%s\n' 'KERNEL=="uinput", SUBSYSTEM=="misc", GROUP="spatiand-pad", MODE="0660", OPTIONS+="static_node=uinput"' 'SUBSYSTEM=="input", ATTRS{name}=="Spatiand Gamepad*", GROUP="spatiand-pad", MODE="0660"' | sudo tee /etc/udev/rules.d/70-spatiand-pad.rules

Then restart the computer. The first rule lets the host make the gamepad, and
the second lets the applications read it. It is a group of its own because who
may write there can make a keyboard as well, and type; and not the system's
`input`, whose members can read every keyboard.

Links
-----

A link an application here opens -- in a chat, a sign-in, a help menu -- opens
in SpatiMesh on your device, in the glasses, while the device is connected
and has SpatiMesh; the card in the corner says so. With no device connected
it opens in this computer's browser, as before, and so does a link to this
computer itself. A sign-in that comes back to the application through
`localhost` is done in SpatiMesh too: for ten minutes the device carries what
comes to that port there back to this computer -- so the port must be free on
the device, and the device stay connected until you are signed in. One that
comes back another way opens here. And if a sign-in cannot finish in the
glasses, the application's window menu (`⋯`) has "Open link on computer" for
a quarter of an hour: the link opens in this computer's browser instead, as
before. To keep one application's links on this computer, give it
`SPATIAND_LINKS=here` in Host settings, under its "Environment".

Applications installed as Flatpak, and some installed as Snap, ask the desktop
to open a link. While nobody is logged in to a desktop on this computer the
host answers them, and their links open on your device like the others'. While
somebody is, that desktop answers, and they open here. To have the host leave
this alone, give the host itself `SPATIAND_PORTAL=off`:
`systemctl --user edit spatiand-host`, and the two lines `[Service]` and
`Environment=SPATIAND_PORTAL=off`; then restart it, which closes the
applications it has open.

What is in the folder
---------------------

    install.sh, uninstall.sh   install or update it; remove it
    spatiand-host/             the programs (bin), FFmpeg (lib), and copies
                               of the system libraries the host loads, used
                               only on a computer that has not got its own
                               (lib/fallback)
    README.txt                 this
    LICENSE                    Spatiand's own licence (MIT)
    THIRD-PARTY.txt            what else is inside, and under which licence
    SOURCE.txt                 where every part's source is, and how it was built

Updating and removing
---------------------

To update, unpack a newer release and run its `install.sh`. A host that is
running is left running, because restarting it closes the applications it has
open; the installer says how to restart it when you are ready.

To remove it: `~/.local/share/spatiand-host/uninstall.sh`. Your paired devices
and the host's list of applications (`~/.config/spatiand-host`) and the shared
settings (`~/.config/spatiand`) stay; delete them yourself if you want them
gone.

Its commands
------------

    spatiand-host --check        what this computer can do as a host
    spatiand-host --pair         pair a device: shows the code to type on it
    spatiand-host --paired       which devices are paired
    spatiand-host --forget NAME  remove a device, on every machine of yours
    spatiand-host --list         the applications it offers

    systemctl --user status spatiand-host     whether it is running
    journalctl --user -u spatiand-host        what it has said

A host that ends by itself is started again after two seconds. One that does so
five times within two minutes is not: then something is wrong that starting it
does not cure, and the second command says what. To start it all the same:

    systemctl --user reset-failed spatiand-host
    systemctl --user start spatiand-host
