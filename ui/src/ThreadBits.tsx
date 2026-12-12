import { useState } from "react";
import { avatarColor, initials } from "./api.ts";
import { Icon } from "./icons.tsx";
import { useContactPhoto } from "./contactPhotos.ts";

export const ThreadIcon = ({ size = 14 }: { size?: number }) => <Icon name="thread" size={size} />;

export function Avatar({ name, address, small, className = "" }: { name: string; address: string; small?: boolean; className?: string }) {
  const label = name || address;
  // the contact's photo when an address book has one for this address; initials on a colour otherwise
  const photo = useContactPhoto(address);
  const [broken, setBroken] = useState<string | null>(null);
  if (photo && broken !== photo) return <img className={`avatar${small ? " sm" : ""} ${className}`} style={{ objectFit: "cover" }} src={photo} alt="" title={label} aria-hidden onError={() => setBroken(photo)} />;
  return <span className={`avatar${small ? " sm" : ""} ${className}`} style={{ background: avatarColor(address || name) }} title={label} aria-hidden>{initials(label)}</span>;
}
