interface User { profile?: { name?: string } }
const user: User = {};
export const result = user.profile?.name ?? "匿名";
