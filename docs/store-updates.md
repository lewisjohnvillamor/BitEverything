# Updating the Microsoft Store

The Store does not update by itself. The [Store update](../.github/workflows/store-update.yml) workflow does it when you start it by hand. It takes a published release, builds its Store packages for x64 and ARM64 again from the tag, runs the Windows App Certification Kit on them, puts both into one upload, waits for your approval, then prepares or sends the update. Texts, pictures, price and answers stay as they are. Only the package and What's new change. It takes releases after 1.2.0, as those before have no package for ARM64.

When the description, features, pictures, privacy answers, notes for reviewers or the reason for full trust must change too, make that submission by hand in Partner Center instead. 1.3.0 was such a version: it keeps the last searches and has a package for ARM64, which the texts for 1.2.0 did not mention. 1.3.1 is not: only What's new changes. The steps for sending 1.3.1 by hand are in [SUBMISSION.md](../marketing/store-submission/SUBMISSION.md#sending-131).

Until the set-up below is done, the workflow stops and says so. You can always upload the package by hand in Partner Center instead.

## One upload for x64 and ARM64

The Store gets one file, `BitEverything-X.Y.Z.0.msixupload`. It holds a bundle (`.msixbundle`) with a package for x64 and one for ARM64, of the same name, publisher and version. [msix-bundle.ps1](../packaging/msix-bundle.ps1) makes it.

- **Why a bundle.** Partner Center would also take one package per processor. But the Store [ranks packages of the same version](https://learn.microsoft.com/windows/apps/publish/publish-your-app/msix/app-package-requirements#package-version-numbering) with x64 first, and Windows 11 on ARM can run x64 packages too, so it could go on getting that one. From a bundle, Windows takes the package made for its processor, and downloads only that.
- **There is no way back.** Once a bundle has been published, [every later submission has to hold one](https://learn.microsoft.com/windows/msix/packaging-tool/bundle-msix-packages). A single `.msix` is then refused.
- **PCs that have the app** get the bundle as a usual update, as the package family stays the same. A PC with ARM64 changes from the x64 package to its own. The workflows try both: they install an older x64 package, update it with the bundle and check that what the app had saved is still there.
- **By hand:** take the file from the artifact `BitEverything-Store-upload` of the [Store certification check](../.github/workflows/store-check.yml), upload it under **Packages** and remove the old x64 package. The table there has to show both x64 and ARM64.

## Set up once

You need no Seller ID. Never paste these values into a chat, an issue or a file.

**1. Link a Microsoft Entra tenant.** In [Partner Center](https://partner.microsoft.com/dashboard), select the gear icon, **Account settings**, then **Tenants**.

- With a work or school tenant: **Associate Microsoft Entra ID with your Partner Center account**.
- Without one: **Create Microsoft Entra ID**. It is free. Keep the new administrator sign-in safe.

If you have an individual account, check this step first. Microsoft does not say whether individual accounts can link a tenant. Some publishers report that it works, and at least one reports that it is refused. If it is refused, keep uploading by hand.

**2. Add the application.** Sign in to Partner Center as the tenant's administrator (a Global administrator there, with the **Manager** role here). Open **Account settings**, **User management**, the **Microsoft Entra applications** tab.

1. Select **Add Microsoft Entra application**, then **Create Microsoft Entra application**.
2. Enter a name, such as `Store updates`, and a Reply URL. Nobody signs in there, so the app's website will do. Select **Next**.
3. Under **Roles applicable to developer programs** choose **Manager**, then **Create**.
4. Open the new application. Note the **Tenant ID** and **Client ID**.
5. Select **Add new key**. Copy the **Key** now, because it is shown once. Note the day it expires.

**3. Store them on GitHub.** In the repository, open **Settings**, **Environments**, **New environment** and name it `store`.

1. Tick **Required reviewers** and add yourself. Leave **Prevent self-review** off. Save.
2. Under **Deployment branches and tags** choose **Selected branches and tags** and add `main`.
3. Under **Environment secrets** add `STORE_TENANT_ID`, `STORE_CLIENT_ID` and `STORE_CLIENT_SECRET` (the Key).

When the key expires, add a new one in Partner Center and replace `STORE_CLIENT_SECRET`.

## Send an update

1. Publish the GitHub release first ([releasing.md](releasing.md)). Its version must be higher than the one in the Store.
2. Open **Actions**, **Store update**, **Run workflow** on `main`. Enter the tag and What's new (1500 characters at most), and leave the choice on **draft**.
3. When the package has passed, approve the run. Its summary shows the package and text that wait in the draft.
4. Run it again with the same tag and **submit**, and approve. An empty What's new keeps the draft's text.

You can also start with **submit**. The draft is optional.

## Good to know

- **Send a draft from the workflow, not Partner Center.** Microsoft warns that a submission made this way and then changed in Partner Center can no longer be sent this way and may get stuck. Partner Center may not show the changes until certification starts.
- **One open submission at a time.** If you started one by hand, finish or delete it in Partner Center first. The workflow stops and leaves it alone. A draft the workflow made for another version, or one the Store refused, has to be deleted there.
- **Certification takes up to three business days.** After it passes, customers see the update within about 15 minutes on average.
- **To hold an update after certification,** choose **Don't publish this submission until I select Publish now** under **Submission options** in a submission you make by hand. The workflow copies that choice from the last published submission.
- **Gradual rollout** is set in Partner Center: on **Packages** for a submission made by hand, then on the app's overview page. Select **Finalize** or **Halt** before the next update, because a rollout in progress blocks it.
