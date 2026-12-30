# Mac target facts and selection intents

`platform::macos_media` collects fresh Disk Arbitration and IOMedia facts without
opening a device node, claiming media, unmounting or writing. `Description` is not
deserializable. Only owned Rust values escape the native collector; framework
objects stay local and are released with their create/copy ownership rules.

BSD name, capacity and registry identity are cross-checked between the disk
description and its IOMedia object, including a second identity observation.
Whole/removable/writable flags must agree between providers. Missing, wrongly typed
or contradictory values stay unknown. No unknown flag becomes permissive.

A `Choice` is an untrusted selection intent containing a canonical whole BSD name,
nonzero registry ID and capacity. It contains no device path or caller-controlled
eligibility flags. Both the selection and fresh native facts must agree before
the intent can be used further. A different name, registry ID or capacity requires
renewed review. Comparing these facts does not establish physical insertion or
exclusive ownership.

The current policy supports known writable removable media on external USB or
Secure Digital transport. Internal USB devices are unavailable; an internal
Secure Digital reader can still expose a removable card. Unknown transport or
location is unavailable. Capacity uses the existing nominal-16-GB minimum
(15,000,000,000 bytes), a 2 TB maximum and block-compatible alignment. The selected
capacity must fit the validated image. Above 64 GiB, a separate acknowledgement
is required; it never overrides another rejection.

`selection_intent` and `verify_facts` are metadata checks, not admission. A complete
producer must still refresh [running-system protection](macos-system-protection.md),
reject affected volumes spanning other disks, retain native claims, prevent
remounts, bind the selected identity/capacity to opened data, and handle removal
and daemon loss. No physical operation or GUI writer is enabled by this module.
The development Mac bundle selects the authenticated operation service without
activating it during assembly; managed activation and full native operations
remain unqualified.

Synthetic tests reject partitions/path aliases, unknown flags, fixed/read-only/
internal/virtual devices, stale selection, invalid capacities, insufficient image
space, missing large-drive acknowledgement and invented override fields. An
additional owned 64 MiB native control compares fresh facts with the independent
opened-descriptor binding and requires that the virtual test medium cannot become
a production selection. No small-image or virtual-device exception exists in
the shipped policy. The Intel Mac owned-media job passed this native facts control
and the existing claimed-I/O/mounted-volume sequence at `abf961f` in
[run 52638644117](https://github.com/UglyEgg/nibos-card-installer/actions/runs/52638644117).
Windows passed the same candidate's owned-media checks; Apple Silicon remains
pending at this checkpoint. These are component results, not full admission or
physical-reader qualification.

API definitions: Apple's [Disk Arbitration disk API](https://developer.apple.com/documentation/diskarbitration/dadisk-h).
