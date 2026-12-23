"use client";

import { useState, useEffect, useRef, type ReactNode } from "react";
import { Pencil } from "lucide-react";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import FallbackAvatar from "@/components/fallback-avatar";

export interface ProfileData {
  fullName: string;
  email: string;
  avatarUrl?: string;
}

export interface EditProfileModalProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  profile: ProfileData;
  lastUpdated?: string;
  onSave: (data: ProfileData) => void | Promise<void>;
  onAvatarEdit?: () => void;
}

export function EditProfileModal({
  open,
  onOpenChange,
  profile,
  lastUpdated,
  onSave,
  onAvatarEdit,
}: EditProfileModalProps) {
  const [draft, setDraft] = useState<ProfileData>(profile);
  const fileInputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (open) setDraft(profile);
  }, [open, profile]);

  const handleAvatarClick = () => fileInputRef.current?.click();

  const handleAvatarFile = (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    if (!file) return;
    const reader = new FileReader();
    reader.onload = () => {
      setDraft((d) => ({ ...d, avatarUrl: reader.result as string }));
    };
    reader.readAsDataURL(file);
    e.target.value = "";
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-screen-sm gap-0 rounded-2xl p-0" onOpenAutoFocus={(e) => e.preventDefault()}>
        <div className="px-8 pt-6 pb-5">
          <DialogTitle className="text-base font-semibold">Edit your profile</DialogTitle>
        </div>

        <div className="grid grid-cols-[1fr_196px] gap-8 px-8 pb-8">
          {/* Left: form */}
          <div className="space-y-5 border-r border-dashed border-border pr-8">
            <Field label="Full name">
              <Input
                value={draft.fullName}
                onChange={(e) => setDraft({ ...draft, fullName: e.target.value })}
                className="rounded-xl"
              />
            </Field>

            <Field label="Email">
              <Input
                type="email"
                value={draft.email}
                readOnly
                className="rounded-xl"
              />
            </Field>

          </div>

          {/* Right: preview */}
          <div className="flex flex-col items-center pt-1">
            <div className="text-muted-foreground mb-3 text-xs">Preview</div>
            <div className="relative">
              <input
                ref={fileInputRef}
                type="file"
                accept="image/*"
                className="hidden"
                onChange={handleAvatarFile}
              />
              <button
                type="button"
                onClick={handleAvatarClick}
                className="bg-muted h-24 w-24 overflow-hidden rounded-full focus:outline-none"
                aria-label="Change avatar"
              >
                {draft.avatarUrl ? (
                  <img
                    src={draft.avatarUrl}
                    alt={draft.fullName}
                    className="h-full w-full object-cover"
                  />
                ) : (
                  <FallbackAvatar
                    name={draft.fullName || "User"}
                    size={96}
                    className="h-full w-full"
                  />
                )}
              </button>
              <button
                type="button"
                onClick={handleAvatarClick}
                className="bg-background absolute right-0 bottom-0 flex h-7 w-7 items-center justify-center rounded-full border border-border shadow-sm hover:bg-accent"
                aria-label="Edit avatar"
              >
                <Pencil className="h-3 w-3" />
              </button>
            </div>
            <div className="mt-3 text-center">
              <div className="text-base font-semibold">{draft.fullName || "Your name"}</div>
            </div>
          </div>
        </div>

        <div className="flex items-center justify-between border-t border-border px-8 py-5">
          <div className="text-muted-foreground text-xs">
            {lastUpdated ? `Last updated: ${lastUpdated}` : ""}
          </div>
          <div className="flex gap-2">
            <Button variant="outline" onClick={() => onOpenChange(false)} className="rounded-full">
              Cancel
            </Button>
            <Button
              onClick={() => onSave(draft)}
              className="rounded-full bg-foreground text-background hover:bg-foreground/90"
            >
              Save changes
            </Button>
          </div>
        </div>
      </DialogContent>
    </Dialog>
  );
}

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="space-y-1.5">
      <Label className="text-muted-foreground text-xs font-normal">{label}</Label>
      {children}
    </div>
  );
}
