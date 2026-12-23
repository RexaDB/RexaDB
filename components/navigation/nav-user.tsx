"use client";

import { useState, useEffect } from "react";
import {
	Avatar,
	AvatarFallback,
	AvatarImage,
} from "@/components/ui/avatar";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuLabel,
	DropdownMenuSeparator,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { UserIcon, LogOutIcon, LogInIcon } from "lucide-react";
import type { User } from "@supabase/supabase-js";
import { EditProfileModal } from "@/components/edit-profile-modal";
import type { ProfileData } from "@/components/edit-profile-modal";
import FallbackAvatar from "@/components/fallback-avatar";
import { getStoredUserProfile } from "@/lib/api/actions-client";
import { getBackendAuth } from "@/lib/supabase/backend-client";
import { activateLocalUserProfile, getStoredLocalModeName, saveProfileName } from "@/lib/auth/user-profile";
import { toast } from "sonner";

export type NavUserProps = {
	name?: string;
	email?: string;
	avatar?: string;
	dropdownAlign?: "start" | "end";
	dropdownSide?: "top" | "right" | "bottom" | "left";
};

export function NavUser({ name, email, avatar, dropdownAlign = "end", dropdownSide }: NavUserProps = {}) {
	const [profileOpen, setProfileOpen] = useState(false);
	const [storedAvatar, setStoredAvatar] = useState<string | undefined>(
		typeof window !== "undefined"
			? window.localStorage.getItem("rexa-db-user-avatar") || undefined
			: undefined,
	);
	const [profile, setProfile] = useState<ProfileData>({
		fullName: name?.trim() || "User",
		email: email?.trim() || "",
		avatarUrl: storedAvatar || avatar || undefined,
	});

	const [resolvedName, setResolvedName] = useState(name?.trim() || "");
	const [resolvedEmail, setResolvedEmail] = useState(email?.trim() || "");
	const [isSessionActive, setIsSessionActive] = useState(false);

	useEffect(() => {
		let mounted = true;

		const applySession = (u: User) => {
			if (!mounted) return;
			setIsSessionActive(true);
			if (!name?.trim()) {
				const n =
					u.user_metadata?.full_name ||
					u.user_metadata?.name ||
					u.user_metadata?.display_name ||
					u.email?.split("@")[0] ||
					"User";
				setResolvedName(n);
			}
			if (!email?.trim() && u.email) setResolvedEmail(u.email);
		};

		const applyLocal = () => {
			if (!mounted) return;
			setIsSessionActive(false);
			const localName = getStoredLocalModeName();
			if (!name?.trim()) setResolvedName(localName || "User");
			if (!email?.trim()) setResolvedEmail("");
			getStoredUserProfile().then((res) => {
				if (!mounted) return;
				if (res.success && res.data) {
					if (!name?.trim() && res.data.name) setResolvedName(res.data.name);
					if (!email?.trim() && res.data.email) setResolvedEmail(res.data.email);
				}
			}).catch(() => {});
		};

		void getBackendAuth().then((auth) =>
			auth.getSession().then(({ data }: any) => {
				if (!mounted) return;
				const u = data.session?.user;
				if (u) {
					applySession(u);
				} else {
					applyLocal();
				}
			}),
		);

		let subscription: { unsubscribe: () => void } | null = null;
		let cancelled = false;
		void getBackendAuth().then((auth) => {
			if (cancelled) return;
			const { data } = auth.onAuthStateChange((_event: any, session: any) => {
				if (session?.user) {
					applySession(session.user);
				} else {
					applyLocal();
				}
			});
			subscription = data.subscription;
		});

		return () => {
			mounted = false;
			cancelled = true;
			subscription?.unsubscribe();
		};
	}, []);


	const displayAvatar = storedAvatar || avatar || "";
	const displayName = name?.trim() || resolvedName || "User";
	const displayEmail = email?.trim() || resolvedEmail || "";
	const user = {
		name: displayName,
		email: displayEmail,
		avatar: displayAvatar,
	};

	useEffect(() => {
		if (!profileOpen) return;

		const load = async () => {
			try {
				const [profileRes, sessionRes] = await Promise.all([
					getStoredUserProfile(),
					(await getBackendAuth()).getSession(),
				]);

				const supabaseUser = sessionRes.data.session?.user;
				const avatarUrl =
					storedAvatar ||
					supabaseUser?.user_metadata?.avatar_url ||
					supabaseUser?.user_metadata?.picture ||
					avatar ||
					undefined;

				setProfile({
					fullName:
						(profileRes.success && profileRes.data?.name) ||
						supabaseUser?.user_metadata?.full_name ||
						supabaseUser?.user_metadata?.name ||
						name?.trim() ||
						"User",
					email:
						(profileRes.success && profileRes.data?.email) ||
						supabaseUser?.email ||
						email?.trim() ||
						"",
					avatarUrl,
				});
			} catch {}
		};
		void load();
	}, [profileOpen]);

	return (
		<>
			<DropdownMenu>
				<DropdownMenuTrigger asChild>
					<Avatar className="size-7 cursor-pointer">
						{user.avatar ? <AvatarImage src={user.avatar} /> : null}
						<AvatarFallback className="overflow-hidden bg-transparent p-0">
							<FallbackAvatar name={user.name || "User"} size={28} />
						</AvatarFallback>
					</Avatar>
				</DropdownMenuTrigger>
				<DropdownMenuContent align={dropdownAlign} side={dropdownSide} className="w-60">
					<DropdownMenuItem className="flex items-center justify-start gap-2">
						<DropdownMenuLabel className="flex items-center gap-3">
							<Avatar className="size-10">
								{user.avatar ? <AvatarImage src={user.avatar} /> : null}
								<AvatarFallback className="overflow-hidden bg-transparent p-0">
									<FallbackAvatar name={user.name || "User"} size={40} />
								</AvatarFallback>
							</Avatar>
							<div>
								<span className="font-medium text-foreground">{user.name}</span>{" "}
								<br />
								<div className="max-w-full overflow-hidden overflow-ellipsis whitespace-nowrap text-muted-foreground text-xs">
									{user.email}
								</div>
							</div>
						</DropdownMenuLabel>
					</DropdownMenuItem>
					<DropdownMenuSeparator />
					<DropdownMenuItem onSelect={() => setProfileOpen(true)}>
						<UserIcon />
						Profile
					</DropdownMenuItem>
					<DropdownMenuSeparator />
					{isSessionActive ? (
						<DropdownMenuItem
							className="w-full cursor-pointer"
							variant="destructive"
							onSelect={async () => {
								const { error } = await (await getBackendAuth()).signOut();
								if (error) {
									toast.error(error.message);
									return;
								}
								// Reset immediately rather than waiting on the
								// onAuthStateChange listener, which can race
								// against activateLocalUserProfile below and
								// briefly show a stale cached local name.
								setIsSessionActive(false);
								setResolvedName("User");
								setResolvedEmail("");
								await activateLocalUserProfile("User");
								toast.success("Signed out.");
							}}
						>
							<LogOutIcon />
							Log out
						</DropdownMenuItem>
					) : (
						<DropdownMenuItem
							className="w-full cursor-pointer"
							onSelect={() => {
								if (typeof window === "undefined") return;
								const redirectUrl = encodeURIComponent(
									window.location.pathname + window.location.search,
								);
								window.location.href = `/auth?redirect_to=${redirectUrl}`;
							}}
						>
							<LogInIcon />
							Sign in
						</DropdownMenuItem>
					)}
				</DropdownMenuContent>
			</DropdownMenu>

			<EditProfileModal
				open={profileOpen}
				onOpenChange={setProfileOpen}
				profile={profile}
				onSave={async (data) => {
                    const next = data.fullName.trim();
                    if (!next) return void toast.error("Enter your name.");
                    try {
                        if (next !== profile.fullName) {
                            if (isSessionActive) await saveProfileName(next);
                            else await activateLocalUserProfile(next);
                            setResolvedName(next);
                        }
                    } catch {
                        toast.error("Could not save your name. Please try again.");
                        return;
                    }
					setProfile({...data, fullName: next});
					if (typeof window !== "undefined") {
						if (data.avatarUrl) {
							window.localStorage.setItem("rexa-db-user-avatar", data.avatarUrl);
						} else {
							window.localStorage.removeItem("rexa-db-user-avatar");
						}
					}
					setStoredAvatar(data.avatarUrl);
					setProfileOpen(false);
				}}
			/>
		</>
	);
}
